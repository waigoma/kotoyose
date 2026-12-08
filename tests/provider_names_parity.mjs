import assert from "node:assert/strict";
import { test } from "node:test";
import * as host from "../assets/console/js/components/provider-names.js";
import * as child from "../child-app/src/web/js/providers/names.js";

test("Host and Child share product-first provider names", () => {
  assert.deepEqual(host.PROVIDER_NAME_TABLE, child.PROVIDER_NAME_TABLE);
  assert.deepEqual(host.PROVIDER_NAME_ALIASES, child.PROVIDER_NAME_ALIASES);
  for (const { providerName } of [host, child]) {
    assert.deepEqual(providerName("claude"), { product: "Claude Code", vendor: "Anthropic" });
    assert.deepEqual(providerName("claude-cli"), { product: "Claude Code", vendor: "Anthropic" });
    assert.deepEqual(providerName("codex-cli"), { product: "Codex", vendor: "OpenAI" });
    assert.deepEqual(providerName("agy"), { product: "Antigravity", vendor: "Google" });
    assert.deepEqual(providerName("my-acp", { displayName: "My Agent" }), { product: "My Agent", vendor: "Custom" });
    assert.deepEqual(providerName("x"), { product: "x", vendor: "Custom" });
  }
});
