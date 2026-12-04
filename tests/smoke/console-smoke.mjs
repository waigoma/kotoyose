// Headless-browser smoke test of the admin console against a running server (not part of `node --test`).
// Config-editor checks intercept every non-GET under /admin/ and answer with 200 so server configuration is untouched.
// The Chat detached-turn check runs real turns on a temporary conversation and deletes it afterward.
//
//   KOTOYOSE_SMOKE_PASSWORD=<admin password> node tests/smoke/console-smoke.mjs [base-url] [--chat-alias <alias>]
//
// Environment: KOTOYOSE_SMOKE_URL (default http://127.0.0.1:8099), KOTOYOSE_SMOKE_USER (default kotoyose-service),
// KOTOYOSE_SMOKE_PASSWORD (required), KOTOYOSE_SMOKE_CHAT_ALIAS (optional; defaults to first configured alias),
// KOTOYOSE_SMOKE_CHAT_TIMEOUT_MS (default 120000), PLAYWRIGHT_NODE_MODULES (directory that holds `playwright`;
// default `npm root -g`), CHROME_PATH (default /usr/bin/google-chrome). Exits 1 when a check fails or the page throws.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";

const args = process.argv.slice(2);
let baseArg = null;
let chatAliasArg = null;
for (let i = 0; i < args.length; i += 1) {
  const arg = args[i];
  if (arg === "--chat-alias") {
    chatAliasArg = args[++i] || "";
  } else if (arg.startsWith("--chat-alias=")) {
    chatAliasArg = arg.slice("--chat-alias=".length);
  } else if (!arg.startsWith("--") && !baseArg) {
    baseArg = arg;
  }
}

const base = (baseArg || process.env.KOTOYOSE_SMOKE_URL || "http://127.0.0.1:8099").replace(/\/$/, "");
const user = process.env.KOTOYOSE_SMOKE_USER || "kotoyose-service";
const password = process.env.KOTOYOSE_SMOKE_PASSWORD;
const chatTimeoutMs = Number(process.env.KOTOYOSE_SMOKE_CHAT_TIMEOUT_MS || 120_000);
const CLEANUP_DELETE_MAX_ATTEMPTS = 5;
const CLEANUP_DELETE_RETRY_DELAY_MS = 500;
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

await check("Sources: no sources shows the empty state; the add flow opens and switches all four kinds", async () => {
  const errors = [];
  const onConsole = (message) => { if (message.type() === "error") errors.push(message.text()); };
  const isList = (url) => url.pathname === "/admin/sources";
  // Answer the list locally so the check does not depend on what the server has imported.
  const listHandler = (route) => (route.request().method() === "GET"
    ? route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ storage: "postgres", sources: [], items: { skills: {}, mcps: {} } }) })
    : route.fallback());
  await page.route(isList, listHandler);
  page.on("console", onConsole);
  try {
    await go("#/sources");
    await page.getByRole("heading", { name: "Sources", exact: true }).waitFor();
    await page.getByText("No sources imported yet.").waitFor();
    assert.ok(await page.getByRole("link", { name: "Add source" }).count() >= 1, "the empty state links to the add flow");

    await go("#/sources/new");
    // The field wrapper and the segmented control are both groups named "Source kind"; use the control.
    const group = page.locator(".seg-group[aria-label='Source kind']");
    await group.waitFor();
    for (const label of ["GitHub", "Claude marketplace", "npm", "Local folder"]) {
      await group.getByRole("button", { name: label, exact: true }).click();
      await page.waitForTimeout(150);
      assert.equal(await group.getByRole("button", { name: label, exact: true }).getAttribute("aria-pressed"), "true", `${label} is selected`);
    }
    assert.deepEqual(errors, [], "no console errors on the Sources pages");
  } finally {
    page.off("console", onConsole);
    await page.unroute(isList, listHandler);
  }
});

// Chat scenario runs real detached turns on a temporary conversation and deletes it afterward.
await page.unroute(/\/admin\//);

await check("Chat: detached turn survives navigation, Stop shows Stopped, Delete removes conversation after reload", async () => {
  const configuredAliases = Object.keys(config.aliases || {});
  const chatAlias = chatAliasArg || process.env.KOTOYOSE_SMOKE_CHAT_ALIAS || configuredAliases[0];
  assert.ok(chatAlias, "the server needs at least one alias (or pass --chat-alias / KOTOYOSE_SMOKE_CHAT_ALIAS)");
  assert.ok(config.aliases?.[chatAlias], `alias '${chatAlias}' not found on server`);

  let createdKey = null;
  try {
    await go("#/chat");
    await page.locator('[data-selection="model"]').click();
    const modelDialog = page.getByRole("dialog", { name: "Model" });
    await modelDialog.getByLabel("Search models").fill(chatAlias);
    await modelDialog.getByRole("radio", { name: chatAlias, exact: true }).first().click();

    const messageBox = page.getByLabel("Message", { exact: true });
    const sendBtn = page.locator("button.chat-send-btn");

    // 1. Start a streaming turn, navigate to another Console page and back while it streams, and verify it completes.
    await messageBox.fill("Count from 1 to 20, one number per line, and end with SMOKE-STREAM-OK.");
    const firstTurnResPromise = page.waitForResponse(
      (res) => res.url().includes("/admin/chat/completions") && res.request().method() === "POST",
      { timeout: chatTimeoutMs },
    );
    await sendBtn.click();
    let chatRoute = "";
    const [firstTurnRes] = await Promise.all([
      firstTurnResPromise,
      page.waitForFunction(() => /^#\/chat\/.+/.test(location.hash), undefined, { timeout: chatTimeoutMs }).then(async () => {
        chatRoute = await hash();
        assert.match(chatRoute, /^#\/chat\/.+/, "hash switched to the new conversation");
        createdKey = decodeURIComponent(chatRoute.slice("#/chat/".length).split("/")[0]);
      }),
    ]);
    assert.equal(firstTurnRes.status(), 200, "first detached turn returned HTTP 200");
    assert.ok(firstTurnRes.headers()["x-kotoyose-turn-id"], "detached turn returned x-kotoyose-turn-id");

    await go("#/usage");
    await page.getByRole("heading", { name: "Usage" }).waitFor();
    await page.waitForTimeout(400);
    await go(chatRoute);

    await page.locator("article.chat-msg--assistant .chat-msg-meta").first().waitFor({ timeout: chatTimeoutMs });
    await page.locator("button.chat-send-btn[aria-label=\"Send\"]").waitFor({ timeout: chatTimeoutMs });
    const firstBubble = page.locator("article.chat-msg--assistant .chat-msg-bubble").first();
    assert.equal(await firstBubble.locator(".error").count(), 0, "navigating away and back did not fail the turn");
    const firstText = (await firstBubble.textContent() || "").trim();
    assert.ok(firstText && firstText !== "Stopped" && firstText !== "(empty response)", `expected completed reply, got ${JSON.stringify(firstText.slice(0, 120))}`);

    // 2. Start a second turn and Stop it; verify it renders "Stopped" (not failed).
    await messageBox.fill("Write a detailed 600-word explanation of how prime numbers are distributed, with 15 numbered paragraphs.");
    const secondTurnResPromise = page.waitForResponse(
      (res) => res.url().includes("/admin/chat/completions") && res.request().method() === "POST",
      { timeout: chatTimeoutMs },
    );
    await sendBtn.click();
    const secondTurnRes = await secondTurnResPromise;
    assert.equal(secondTurnRes.status(), 200, "second detached turn returned HTTP 200");

    const stopBtn = page.locator("button.chat-send-btn[aria-label=\"Stop\"]");
    await stopBtn.waitFor({ timeout: chatTimeoutMs });
    await stopBtn.click();

    await page.locator("button.chat-send-btn[aria-label=\"Send\"]").waitFor({ timeout: chatTimeoutMs });
    const secondBubble = page.locator("article.chat-msg--assistant").nth(1).locator(".chat-msg-bubble");
    await secondBubble.waitFor();
    assert.match(await secondBubble.textContent() || "", /Stopped/, "stopped turn displays Stopped");
    assert.equal(await secondBubble.locator(".error").count(), 0, "stopped turn does not render an error");
    assert.equal(
      await page.locator("a.chat-session-item[aria-current='true'] .chat-session-status.is-negative").count(),
      0,
      "stopped turn does not mark the sidebar item as Failed",
    );

    // 3. Delete the conversation and verify it stays gone after a page reload.
    await page.getByRole("button", { name: "Conversation actions" }).click();
    await page.getByRole("menuitem", { name: "Delete", exact: true }).click();
    const deleteBtn = page.getByRole("alertdialog").getByRole("button", { name: "Confirm delete", exact: true });
    await deleteBtn.waitFor();
    const deleteResPromise = page.waitForResponse(
      (res) => res.url().includes(`/admin/sessions/${encodeURIComponent(createdKey)}`) && res.request().method() === "DELETE",
      { timeout: chatTimeoutMs },
    );
    await deleteBtn.click();
    const deleteRes = await deleteResPromise;
    assert.equal(deleteRes.status(), 204, "DELETE /admin/sessions/{key} returned 204");

    await page.getByRole("heading", { name: "Start a conversation" }).waitFor();
    await page.reload({ waitUntil: "networkidle" });
    await go("#/chat");
    await page.locator(".chat-sidebar-list").waitFor();
    await page.waitForTimeout(300);
    assert.equal(
      await page.locator(`a.chat-session-item[href*="${encodeURIComponent(createdKey)}"]`).count(),
      0,
      "deleted conversation is absent from sidebar after reload",
    );
    const remainingTurns = await page.evaluate(async (key) => {
      const res = await fetch(`/admin/sessions/${encodeURIComponent(key)}`, { headers: { "X-Kotoyose-Admin": "1" } });
      return (await res.json())?.turns?.length ?? 0;
    }, createdKey);
    assert.equal(remainingTurns, 0, "deleted conversation has no turns on server after reload");
    createdKey = null;
  } finally {
    if (createdKey) {
      const cleanup = await page.evaluate(
        async ({ key, maxAttempts, retryDelayMs }) => {
          try {
            const turnsRes = await fetch("/admin/chat/turns", { headers: { "X-Kotoyose-Admin": "1" } });
            if (turnsRes.ok) {
              const { turns = [] } = await turnsRes.json();
              for (const turn of turns) {
                if (turn.conversation_key === key && (turn.status === "running" || turn.status === "awaiting_approval")) {
                  await fetch(`/admin/chat/turns/${encodeURIComponent(turn.turn_id)}/cancel`, {
                    method: "POST",
                    headers: { "X-Kotoyose-Admin": "1" },
                  });
                }
              }
            }
            let lastStatus = null;
            for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
              const delRes = await fetch(`/admin/sessions/${encodeURIComponent(key)}`, {
                method: "DELETE",
                headers: { "X-Kotoyose-Admin": "1" },
              });
              lastStatus = delRes.status;
              if (delRes.ok || delRes.status === 404) return { ok: true, status: delRes.status };
              if (delRes.status !== 409 || attempt === maxAttempts) break;
              await new Promise((resolve) => setTimeout(resolve, retryDelayMs));
            }
            return { ok: false, status: lastStatus };
          } catch {
            return { ok: false, status: "request-error" };
          }
        },
        { key: createdKey, maxAttempts: CLEANUP_DELETE_MAX_ATTEMPTS, retryDelayMs: CLEANUP_DELETE_RETRY_DELAY_MS },
      ).catch(() => ({ ok: false, status: "evaluate-error" }));
      if (!cleanup?.ok) {
        console.warn(`WARN  cleanup DELETE failed for conversation ${createdKey} (status=${cleanup?.status ?? "unknown"})`);
      }
    }
  }
});

await browser.close();
for (const [verdict, name, detail] of results) console.log(`${verdict}  ${name}${detail ? `\n      ${detail}` : ""}`);
if (pageErrors.length) console.log(`FAIL  page errors:\n      ${pageErrors.join("\n      ")}`);
else console.log("PASS  no page errors");
if (writes.some((write) => !write.path.startsWith("/admin/"))) console.log("note: unexpected write paths", writes);
process.exit(results.some(([verdict]) => verdict === "FAIL") || pageErrors.length ? 1 : 0);
