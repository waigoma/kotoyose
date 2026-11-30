import assert from "node:assert/strict";
import test from "node:test";

import { declarationSummary } from "./provider-declaration-view.js";

test("declaration summary keeps names, hashes, commands, and artifact URLs as text", () => {
  const summary = declarationSummary({
    id: "fake-cli",
    display_name: "Fake <cli>",
    publisher: "Example & Co",
    sha256: "ab".repeat(32),
    commands: [{ argv: ["fake-cli", "login"] }, { argv: ["fake-cli", "acp", "--model", "{model}"] }],
    artifacts: [{ url: "https://example.com/fake-cli", sha256: "sha256:" + "cd".repeat(32) }],
  });
  assert.equal(summary.title, "Fake <cli>");
  assert.equal(summary.publisher, "Example & Co");
  assert.equal(summary.sha256, "ab".repeat(32));
  assert.deepEqual(summary.commands, ["fake-cli login", "fake-cli acp --model {model}"]);
  assert.deepEqual(summary.artifacts, ["https://example.com/fake-cli sha256:" + "cd".repeat(32)]);
  assert.deepEqual(summary.officialInstallers, []);
});

test("declaration summary formats official installer commands and ordered candidate paths as text", () => {
  const summary = declarationSummary({
    official_installers: [
      { platform: "linux-x64", command: "curl -fsSL 'https://example.com/install.sh' | bash",
        binary_paths: ["$HOME/<bin>/example", "$HOME/.local/bin/example"] },
      { platform: "windows-x64", command: "powershell -ExecutionPolicy ByPass -c \"irm 'https://example.com/install.ps1' | iex\"" },
    ],
  });
  assert.deepEqual(summary.officialInstallers, [
    "linux-x64: curl -fsSL 'https://example.com/install.sh' | bash ($HOME/<bin>/example, $HOME/.local/bin/example)",
    "windows-x64: powershell -ExecutionPolicy ByPass -c \"irm 'https://example.com/install.ps1' | iex\"",
  ]);
});
