import { test } from "node:test";
import assert from "node:assert/strict";
import { dividerModel, forkFields, legacyHandoff } from "./handoff-divider-model.js";

test("record labels and carried counts", () => {
  assert.deepEqual(dividerModel({ from: "Claude", to: "Codex", turns_included: 12, file: "transcript.md" }),
    { label: "Claude → Codex · 12 turns carried", from: "Claude", to: "Codex", countText: "12 turns carried", file: "transcript.md", tail: null });
  assert.equal(dividerModel({ from: "A", to: "B", turns_included: 1 }).label, "A → B · 1 turn carried");
});

test("legacy prefix is split for display and ordinary messages are untouched", () => {
  assert.equal(legacyHandoff("ordinary text", "B"), null);
  assert.deepEqual(legacyHandoff("Previous conversation:\nUser: One\nAssistant: Reply\n\nUser: Two\nAssistant: Done\n\nNew request", "B"),
    { prompt: "New request", record: { from: "Previous model", to: "B", turns_included: 2,
      tail: "User: One\nAssistant: Reply\n\nUser: Two\nAssistant: Done" } });
});

test("keeps multi-paragraph answers and leaves messages without an Assistant marker intact", () => {
  const tail = "User: Question\nAssistant: Paragraph one\n\nParagraph two";
  assert.equal(legacyHandoff(`Previous conversation:\n${tail}\n\nNext`, "B").record.tail, tail);
  assert.equal(legacyHandoff("Previous conversation:\nUser: Question\n\nNext", "B"), null);
});

test("fork fields preserve the preview selection", () => {
  assert.deepEqual(forkFields({ model: "B" }, {
    source_conversation_key: "source", source_provider: "claude", source_runtime_session_id: "runtime",
  }), { model: "B", handoff: {
    source_session: "source", source_provider: "claude", source_runtime_session_id: "runtime",
  } });
});
