import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";
import { startChildMockServer } from "./child-mock-server.mjs";

const modules = process.env.PLAYWRIGHT_NODE_MODULES || execFileSync("npm", ["root", "-g"], { encoding: "utf8" }).trim();
const { chromium } = createRequire(join(modules, "/"))("playwright");

const { server, url } = await startChildMockServer();
try {
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROME_PATH || "/usr/bin/google-chrome",
  });
  const errors = [];
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 860 } });
    page.setDefaultTimeout(5_000);
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (entry) => {
      if (entry.type() === "error") errors.push(entry.text());
    });
    page.on("response", (response) => {
      if (response.status() >= 400) errors.push(`${response.status()} ${response.url()}`);
    });
    const navigate = (name) => page.locator(`button[data-page="${name}"]`).click();

    await page.goto(`${url}/#smoke`);
    await page.locator("#providers #component-rows").getByText("Logged in", { exact: true }).waitFor();

    await navigate("connection");
    await page.getByRole("heading", { name: "Connected · smoke-host", exact: true }).waitFor();
    assert.match(await page.locator("#versions").textContent(), /Child smoke/);

    await navigate("settings");
    await page.locator("#settings #idle-inputs:enabled").waitFor();
    assert.equal(await page.locator("#idle").inputValue(), "321");

    await navigate("workspace");
    const folder = page.locator("#workspace #roots input");
    await folder.waitFor();
    assert.equal(await folder.inputValue(), "/smoke");
    await folder.fill("/smoke-edited");
    await navigate("settings");
    const dialog = page.getByRole("alertdialog", { name: "Discard unsaved changes and reload the policy?" });
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await dialog.waitFor({ state: "hidden" });
    assert.ok(await folder.isVisible(), "Workspace remains visible after Cancel");
    assert.equal(await folder.inputValue(), "/smoke-edited");

    assert.deepEqual(errors, [], "Browser errors");
    console.log("PASS  Child pages, unsaved policy confirmation and Cancel, no browser errors");
  } catch (error) {
    if (errors.length) console.error("Browser errors:", errors);
    throw error;
  } finally {
    await browser.close();
  }
} finally {
  await new Promise((resolve, reject) => {
    server.close((error) => error ? reject(error) : resolve());
  });
}
