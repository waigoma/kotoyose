// Pure helpers behind the Secrets and Endpoint pages.
import assert from "node:assert/strict";
import { test } from "node:test";

const secrets = await import("../assets/console/js/pages/secrets/model.js");
const endpoint = await import("../assets/console/js/pages/endpoint/model.js");

test("suggestSecretName normalizes to a safe lowercase name", () => {
  assert.equal(secrets.suggestSecretName("OPENAI_API_KEY"), "openai_api_key");
  assert.equal(secrets.suggestSecretName("  a b/c  "), "a-b-c");
  assert.equal(secrets.suggestSecretName(""), "secret-key");
  assert.equal(secrets.suggestSecretName("x".repeat(200)).length, 128);
});

test("collectFallbackUnmanaged lists env: connections and literal MCP values only", () => {
  const items = secrets.collectFallbackUnmanaged({
    connections: { a: { provider: "openai", secret: "env:OPENAI_API_KEY" }, b: { provider: "x", secret: "secret:b" } },
    mcps: {
      hub: { headers: { Authorization: "Bearer abc", "X-Forward": "{{header:X-Forward}}", Empty: "" }, env: { TOKEN: "t" } },
      none: {},
    },
  });
  assert.deepEqual(items.map((item) => [item.label, item.current, item.suggested_name]), [
    ["connection:a (openai)", "env:OPENAI_API_KEY", "openai_api_key"],
    ["mcp:hub env.TOKEN", "literal", "hub-token"],
    ["mcp:hub headers.Authorization", "literal", "hub-authorization"],
  ]);
});

test("formatMasked and updatedStamp", () => {
  assert.equal(secrets.formatMasked({ set: false }), "—");
  assert.equal(secrets.formatMasked({ set: true }), "••••");
  assert.equal(secrets.formatMasked({ set: true, last4: "abcd" }), "••••abcd");
  assert.equal(secrets.updatedStamp("2026-12-01T10:20:30.123Z"), "2026-12-01 10:20:30");
  assert.equal(secrets.updatedStamp(null), "");
});

test("client summary and enrollment helpers", () => {
  assert.deepEqual(endpoint.clientSummaryParts({ aliases: ["*"], places: ["local", "child:win"], max_surface: "write", workspace_roots: [] }),
    ["Models: All models", "Places: Host, child:win", "Max permission: Write", "chat only"]);
  const client = { places: ["isolated", "child:win", "child:gone"] };
  assert.deepEqual(endpoint.unenrolledPlaces(client, new Set(["child:win"])), ["child:gone"]);
  assert.deepEqual(endpoint.unenrolledPlaces(client, null), []);
  assert.equal(endpoint.clientHash("a b"), "#/settings/endpoint/clients/a%20b");
});
