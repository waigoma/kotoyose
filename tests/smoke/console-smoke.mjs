// Headless-browser smoke test of the admin console against a running server (not part of `node --test`).
// Every write the console sends (any non-GET under /admin/ except the login) is intercepted and answered with 200,
// so the server's configuration is never changed.
//
//   KOTOYOSE_SMOKE_PASSWORD=<admin password> node tests/smoke/console-smoke.mjs [base-url]
//
// Environment: KOTOYOSE_SMOKE_URL (default http://127.0.0.1:8099), KOTOYOSE_SMOKE_USER (default kotoyose-service),
// KOTOYOSE_SMOKE_PASSWORD (required), PLAYWRIGHT_NODE_MODULES (directory that holds `playwright`; default
// `npm root -g`), CHROME_PATH (default /usr/bin/google-chrome). Exits 1 when a check fails or the page throws.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";

const base = (process.argv[2] || process.env.KOTOYOSE_SMOKE_URL || "http://127.0.0.1:8099").replace(/\/$/, "");
const user = process.env.KOTOYOSE_SMOKE_USER || "kotoyose-service";
const password = process.env.KOTOYOSE_SMOKE_PASSWORD;
if (!password) {
  console.error("Set KOTOYOSE_SMOKE_PASSWORD to the admin password of the server under test.");
  process.exit(2);
}
const modules = process.env.PLAYWRIGHT_NODE_MODULES || execFileSync("npm", ["root", "-g"], { encoding: "utf8" }).trim();
const { chromium } = createRequire(join(modules, "/"))("playwright");

const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_PATH || "/usr/bin/google-chrome" });
const page = await (await browser.newContext({ viewport: { width: 1280, height: 860 } })).newPage();
const pageErrors = [];
page.on("pageerror", (error) => pageErrors.push(`${page.url()}: ${error.message}`));
const results = [];

async function check(name, run) {
  try {
    await run();
    results.push(["PASS", name]);
  } catch (error) {
    results.push(["FAIL", name, `${error.message.split("\n")[0]} (${(error.stack || "").split("\n").find((line) => line.includes("console-smoke")) || ""})`]);
  }
}

const ui = `${base}/admin/ui`;
const hash = () => page.evaluate(() => location.hash);
const go = async (route) => {
  await page.evaluate((target) => { location.hash = target; }, route);
  await page.waitForTimeout(300);
};
const peek = page.locator("aside.peek-panel");
const dialog = page.getByRole("alertdialog");

// Sign in, then answer every write locally.
await page.goto(ui, { waitUntil: "networkidle" });
if (await page.getByLabel("Username").count()) {
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.waitForURL(/\/admin\/ui/);
}
const writes = [];
await page.route(/\/admin\//, async (route) => {
  const request = route.request();
  if (request.method() === "GET" || request.resourceType() === "document") return route.continue();
  writes.push({ method: request.method(), path: new URL(request.url()).pathname, body: request.postDataJSON() });
  return route.fulfill({ status: 200, contentType: "application/json", body: "{\"status\":\"ok\"}" });
});
const config = await page.evaluate(async () => (await fetch("/admin/config", { headers: { "X-Kotoyose-Admin": "1" } })).json());

await check("prompt peek: a Used-by link with unsaved edits asks; Keep editing stays, Discard follows", async () => {
  const users = new Map();
  for (const [alias, value] of Object.entries(config.aliases || {})) {
    for (const name of value.prompts || []) users.set(name, alias);
  }
  const name = Object.keys(config.prompts || {}).find((prompt) => users.has(prompt));
  assert.ok(name, "the server needs a prompt that an alias uses");
  await go(`#/prompts/${encodeURIComponent(name)}`);
  await peek.getByRole("button", { name: "Save changes" }).waitFor();
  const content = peek.getByLabel("Content", { exact: true });
  if (await content.isVisible()) await content.fill(`${await content.inputValue()}\nsmoke edit`);
  else await peek.getByLabel("Description", { exact: true }).fill("smoke edit");
  const before = await hash();
  await peek.locator("a.place-tag").first().click();
  await dialog.waitFor();
  assert.match(await dialog.textContent(), /Discard unsaved changes\?/);
  assert.equal(await hash(), before, "the address stays on the prompt while asking");
  await dialog.getByRole("button", { name: "Keep editing" }).click();
  await page.waitForTimeout(200);
  assert.equal(await dialog.count(), 0);
  assert.equal(await hash(), before);
  assert.ok(await peek.isVisible(), "the panel and its edits stay");

  await page.keyboard.press("Escape");
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "Keep editing" }).click();

  await page.goBack();
  await dialog.waitFor();
  assert.equal(await hash(), before, "Back asks too");
  await dialog.getByRole("button", { name: "Discard changes" }).click();
  await page.waitForTimeout(500);
  assert.notEqual(await hash(), before, "Discard leaves the panel");
  assert.equal(await dialog.count(), 0);

  await go(before);
  await peek.getByLabel("Description", { exact: true }).fill("smoke edit again");
  const link = peek.locator("a.place-tag").first();
  const target = await link.getAttribute("href");
  await link.click();
  await dialog.getByRole("button", { name: "Discard changes" }).click();
  await page.waitForTimeout(500);
  assert.equal(await hash(), target, "Discard follows the Used-by link");
  assert.match(await peek.textContent(), /Model & connection/, "the alias editor opened");
});

await check("dirty peek: reloading the tab gets the browser's beforeunload warning", async () => {
  const name = Object.keys(config.prompts || {})[0];
  await go(`#/prompts/${encodeURIComponent(name)}`);
  const description = peek.getByLabel("Description", { exact: true });
  await description.waitFor();
  await description.fill("unsaved");
  let asked = null;
  page.once("dialog", async (prompt) => {
    asked = prompt.type();
    await prompt.dismiss();
  });
  await page.reload({ timeout: 3000 }).catch(() => {});
  await page.waitForTimeout(300);
  assert.equal(asked, "beforeunload");
  page.once("dialog", (prompt) => prompt.accept());
  await page.reload({ waitUntil: "networkidle" });
});

await check("alias save keeps the order of its references; ticking appends, ↑ moves", async () => {
  const [alias, value] = Object.entries(config.aliases || {}).find(([, item]) => (item.prompts || []).length >= 2) || [];
  assert.ok(alias, "the server needs an alias with two prompts or more");
  await go(`#/aliases/${encodeURIComponent(alias)}`);
  const save = peek.getByRole("button", { name: "Save changes" });
  await save.waitFor();
  writes.length = 0;
  await save.click();
  await page.waitForTimeout(500);
  const first = writes.find((write) => write.method === "PUT" && write.path.endsWith(`/aliases/${encodeURIComponent(alias)}`));
  assert.ok(first, "the save was sent");
  assert.deepEqual(first.body.prompts, value.prompts, "saving without touching keeps the saved order");

  const spare = Object.keys(config.prompts || {}).find((name) => !value.prompts.includes(name));
  if (!spare) return;
  const prompts = peek.getByRole("group", { name: "Prompts" });
  await prompts.locator(`input[type=checkbox][value="${spare}"]`).check();
  await prompts.getByRole("button", { name: `Move ${spare} up` }).click();
  writes.length = 0;
  await save.click();
  await page.waitForTimeout(500);
  const expected = [...value.prompts.slice(0, -1), spare, value.prompts.at(-1)];
  assert.deepEqual(writes.find((write) => write.method === "PUT")?.body.prompts, expected);
});

await check("MCP peek renders its editor, check, Secrets and Used by sections", async () => {
  const name = Object.keys(config.mcps || {})[0];
  assert.ok(name, "the server needs an MCP server");
  await go(`#/mcps/${encodeURIComponent(name)}`);
  await peek.getByRole("button", { name: "Check" }).waitFor();
  const text = await peek.textContent();
  for (const part of ["Transport", "Connection check", "Secrets", "Used by"]) assert.ok(text.includes(part), part);
  assert.equal(await peek.getByRole("button", { name: "Save changes" }).isDisabled(), true, "nothing to save yet");
  await go("#/mcps/new");
  await peek.getByRole("button", { name: "Create" }).waitFor();
});

await browser.close();
for (const [verdict, name, detail] of results) console.log(`${verdict}  ${name}${detail ? `\n      ${detail}` : ""}`);
if (pageErrors.length) console.log(`FAIL  page errors:\n      ${pageErrors.join("\n      ")}`);
else console.log("PASS  no page errors");
if (writes.some((write) => !write.path.startsWith("/admin/"))) console.log("note: unexpected write paths", writes);
process.exit(results.some(([verdict]) => verdict === "FAIL") || pageErrors.length ? 1 : 0);
