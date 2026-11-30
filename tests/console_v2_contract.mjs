import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { api } from "../assets/console/js/core/api.js";

const root = "assets/console/js";
async function files(dir) {
  return (await Promise.all((await readdir(dir, { withFileTypes: true })).map((entry) => entry.isDirectory() ? files(join(dir, entry.name)) : join(dir, entry.name)))).flat();
}
const router = await readFile("crates/kotoyose-server/src/router.rs", "utf8");
const routePaths = [...router.matchAll(/\.route\(\s*"([^"]+)"/g)].map((match) => match[1]);
const routeRegex = routePaths.map((path) => new RegExp(`^${path.replace(/\{\*[^}]+\}/g, '.+').replace(/\{[^}]+\}/g, '[^/]+')}$`));
const calls = [];
globalThis.fetch = async (path, init) => {
  calls.push({ path, ...init });
  assert.ok(routeRegex.some((regex) => regex.test(path.split('?')[0])), `${init.method} ${path} must exist in router.rs`);
  return { status: 200, ok: true, text: async () => "{}" };
};
const bodies = {
  startConnectionLogin: ["id/name"], pollConnectionLogin: ["id/name", "session/name"],
  submitConnectionLoginCode: ["id/name", "session/name", "code"], cancelConnectionLogin: ["id/name", "session/name"],
  saveSettings: [{ ordinary: 42 }], saveProviderOrder: [["claude"]],
  enrollChild: ["child name", "host:8443"], runImport: [{ path: "/tmp/source", source_kind: "codex" }],
  sessions: [20, 2, { includeSubagents: true, q: "some query" }],
  interactions: [20], hourlyStats: [24], interactionEvents: ["id/name", 3],
  handoffPreview: [{ model: "alias" }], continueSession: [{ model: "alias" }],
  uploadProviderDeclaration: ['{"id":"declaration"}'], chatStream: [{ model: "alias", stream: true }],
};
for (const [name, method] of Object.entries(api)) {
  await method(...(bodies[name] || ["id/name", {}, "purpose"]));
  const call = calls.at(-1);
  if (/ConnectionLogin/.test(name)) {
    const expected = { startConnectionLogin: "POST", pollConnectionLogin: "GET", submitConnectionLoginCode: "POST", cancelConnectionLogin: "DELETE" };
    assert.equal(call.method, expected[name]);
    assert.equal(call.path, `/admin/connections/id%2Fname/login${name === "startConnectionLogin" ? "" : "/session%2Fname"}${name === "submitConnectionLoginCode" ? "/code" : ""}`);
    if (name === "submitConnectionLoginCode") assert.deepEqual(JSON.parse(call.body), { code: "code" });
  }
  if (/^put/.test(name)) assert.equal(call.method, "PUT", name);
  if (/^delete/.test(name)) assert.equal(call.method, "DELETE", name);
  if (/^(probe|refresh|enroll|collect|push|run|reload|create|revoke|install|upload|bump|decide)/.test(name)) assert.equal(call.method, "POST", name);
}
const sourceFiles = await files(root);
const dead = /\/admin\/(?:routes|models|prompt-files|mcp-probe|native\/options|imports\/(?:sources|runs|children))|\/(?:claude-login|cli-login|claude-setup-token|enrollment-codes|events\/stream)|\/tools\/.*\/install/;
for (const path of sourceFiles.filter((path) => path.endsWith('.js'))) {
  const source = await readFile(path, "utf8");
  assert.doesNotMatch(source, dead, path);
  for (const [, name] of source.matchAll(/\bapi\.(\w+)\b(?!\.)/g)) if (name !== "js") assert.equal(typeof api[name], "function", `${path}: api.${name}`);
  for (const [, module] of source.matchAll(/from\s+["'](\.[^"']+)["']/g)) {
    await readFile(join(path.slice(0, path.lastIndexOf('/')), module), "utf8");
  }
}
console.log(`Console v2 contract: ${Object.keys(api).length} API methods and ${sourceFiles.length} files verified`);

const { usageByRef } = await import("../assets/console/js/core/references.js");
assert.deepEqual(usageByRef({ aliases: { child: { place: "child:win", mcps: ["mcp"] } } }, "mcps").get("mcp"), { models: ["child"] });

const { providerOf } = await import("../assets/console/js/components/provider-badges.js");
for (const [id, driver, provider] of [
  ["grok-cli", "acp", "grok"], ["antigravity-cli", "acp", "antigravity"],
  ["cursor-cli", "acp", "cursor"], ["claude-cli", "claude", "claude"], ["codex-cli", "codex", "codex"],
]) assert.equal(providerOf({ id, driver, provider }, {}), provider);
assert.equal(providerOf({ connection: "x", provider: "grok", driver: "acp" }, { connections: { x: { provider: "AGY" } } }), "antigravity");
assert.equal(providerOf({ provider: "openai", auth: { type: "subscription" } }, {}), "codex");
assert.equal(providerOf({ provider: "openai", auth: { type: "apikey" } }, {}), "openai");
