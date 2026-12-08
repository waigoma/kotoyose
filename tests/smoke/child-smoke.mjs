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
    const page = await browser.newPage({ viewport: { width: 1280, height: 760 } });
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
    await page.getByRole("heading", { name: "Claude — login expired", exact: true }).waitFor();
    assert.equal(await page.locator("#versions").textContent(), "Child vsmoke · Host v2.4.0");
    assert.equal(await page.locator("#provider-attention-count").textContent(), "1");
    await page.locator("#overview-attention").getByRole("button", { name: "Log in", exact: true }).click();
    const providerList = page.getByRole("navigation", { name: "Providers list" });
    const selectedProvider = providerList.locator('button[aria-current="true"]');
    const detail = page.locator("#component-rows article");
    await detail.getByRole("heading", { name: "Claude" }).waitFor();
    assert.equal(await selectedProvider.textContent(), "ClaudeLogin expired");
    await detail.getByText("Sign in with the official Claude Code CLI using claude auth login.", { exact: true }).waitFor();
    assert.equal(await selectedProvider.locator(".dot.warning").count(), 1);
    assert.equal(await detail.locator(".dot.warning").count(), 1);
    assert.ok(await selectedProvider.evaluate((row) => document.activeElement === row));
    await selectedProvider.press("Enter");
    await detail.getByRole("heading", { name: "Claude" }).waitFor();
    assert.ok(await selectedProvider.evaluate((row) => document.activeElement === row));
    const listBox = await providerList.boundingBox();
    const detailBox = await detail.boundingBox();
    assert.ok(listBox.x + listBox.width < detailBox.x, "The provider list is beside the detail on desktop");
    await page.setViewportSize({ width: 480, height: 760 });
    const narrowList = await providerList.boundingBox();
    const narrowDetail = await detail.boundingBox();
    assert.ok(narrowList.y + narrowList.height < narrowDetail.y, "The provider list is above the detail on narrow screens");
    await page.setViewportSize({ width: 1280, height: 760 });
    await navigate("overview");

    const account = page.locator("#account-button");
    const accountBox = await account.boundingBox();
    assert.ok(accountBox.y + accountBox.height <= 760, "Account stays inside the viewport");
    await account.click();
    await page.getByText("Child vsmoke · Host smoke-host").waitFor();
    await page.locator("#menu-settings").click();
    await page.setViewportSize({ width: 1280, height: 400 });
    const shortAccountBox = await account.boundingBox();
    assert.ok(shortAccountBox.y + shortAccountBox.height <= 400);
    const settingsScroll = await page.locator("#settings-nav").evaluate((nav) => {
      nav.scrollTop = nav.scrollHeight;
      return nav.scrollTop;
    });
    assert.ok(settingsScroll > 0, "Settings navigation scrolls in a short window");
    assert.deepEqual(await account.boundingBox(), shortAccountBox, "Scrolling the nav leaves the account pinned");
    await page.setViewportSize({ width: 1280, height: 760 });
    await navigate("settings/startup");
    await page.locator("#settings #idle-inputs:enabled").waitFor();
    assert.equal(await page.locator("#idle").inputValue(), "321");

    await navigate("settings/folders");
    const folder = page.locator("#roots input");
    await folder.waitFor();
    assert.equal(await folder.inputValue(), "/smoke");
    await folder.fill("");
    await navigate("settings/sandbox");
    await page.locator("#save-policy").click();
    await folder.waitFor();
    assert.equal(await folder.evaluate((input) => input === document.activeElement), true);
    await folder.fill("/smoke-edited");
    await navigate("settings/startup");
    const dialog = page.getByRole("alertdialog", { name: "Discard unsaved changes and reload the policy?" });
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await dialog.waitFor({ state: "hidden" });
    assert.ok(await folder.isVisible(), "Folders remains visible after Cancel");
    assert.equal(await folder.inputValue(), "/smoke-edited");

    await page.locator("#settings-back").click();
    await dialog.getByRole("button", { name: "Confirm", exact: true }).click();
    await page.getByRole("button", { name: "Check all", exact: true }).click();
    await page.locator("#overview-provider-rows").getByText("Logged in", { exact: true }).waitFor();
    assert.equal(await page.locator("#provider-attention-count").isVisible(), false);
    await navigate("providers");
    await page.locator("#providers #component-rows").getByText("Logged in", { exact: true }).waitFor();

    assert.deepEqual(errors, [], "Browser errors");
    console.log("PASS  Child Overview, provider selection and refresh, Settings and policy confirmation, no browser errors");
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
