import assert from "node:assert/strict";
import test from "node:test";
import { canRewind, rewindDraft, rewindFields, REWIND_CONFIRM } from "./rewind-model.js";
import { dividerModel } from "./handoff-divider-model.js";

test("only prior user turns in idle conversations offer rewind", () => {
  const turn = { id: 2, prompt: "edit me", status: "completed" };
  assert.equal(canRewind(turn, { source: "original", running: false }), true);
  assert.equal(canRewind(turn, { source: "original", running: true }), false);
  assert.equal(canRewind({ ...turn, status: "in_progress" }, { source: "original" }), false);
  assert.equal(canRewind({ ...turn, prompt: "" }, { source: "original" }), false);
  assert.equal(canRewind(turn, { source: null }), false);
  const attachmentOnly = { ...turn, prompt: "", metadata: { messages: [{ role: "user" }] } };
  assert.equal(canRewind(attachmentOnly, { source: "original" }), true);
  assert.equal(rewindDraft({ source: "original", turns: [attachmentOnly] }, attachmentOnly).text, "");
});

test("rewind prefill and first request preserve the selection and cut", () => {
  const turns = [{ id: 2, prompt: "before" }, { id: 3, prompt: "😀".repeat(41) }, { id: 4, prompt: "after" }];
  const draft = rewindDraft({ source: "original", provider: "claude", runtime: "session", turns, inherited: [{ id: 1 }] }, turns[1]);
  assert.deepEqual(draft.kept.map(({ id }) => id), [1, 2]);
  assert.equal(draft.text, turns[1].prompt);
  assert.deepEqual(rewindFields({ model: "selected" }, draft), {
    model: "selected",
    rewind: { source_session: "original", source_provider: "claude", source_runtime_session_id: "session", before_interaction: 3 },
  });
  assert.deepEqual(rewindFields({ model: "selected" }, null), { model: "selected" });
  assert.equal(dividerModel(draft.divider).label, `↺ Rewound from "${"😀".repeat(40)}" · 2 turns kept`);
  assert.equal(dividerModel({ ...draft.divider, mode: "handoff" }).countText, "2 turns carried");
  assert.match(dividerModel({ ...draft.divider, kept_truncated: true }).label, /history truncated$/);
  assert.equal(REWIND_CONFIRM, "Rewind to before this message? The conversation forks; the original stays in the sidebar. Only the conversation goes back — file changes stay.");
});

test("rewind preserves live attachments and restores saved supported images", () => {
  const image = "data:image/png;base64,AAAA";
  const saved = {
    id: 1, prompt: "image",
    metadata: { messages: [{ role: "user", content: [{ type: "image_url", image_url: { url: image } }] }] },
  };
  const draft = (turn) => rewindDraft({ source: "source", turns: [turn] }, turn);
  assert.deepEqual(draft(saved).attachments, [{ kind: "image", name: "Image 1", dataUrl: image }]);
  assert.equal(draft(saved).attachmentsMissing, false);
  const attachments = [{ kind: "text", name: "example.txt", text: "example" }];
  assert.deepEqual(draft({ ...saved, attachments }).attachments, attachments);
  assert.equal(draft({ id: 2, prompt: '<attached_file name="example.txt">example</attached_file>' }).attachmentsMissing, true);
});

test("a wake turn with only notifications cannot be rewound", () => {
  const noticeOnly = "<agent-notification>\n<task-id>t1</task-id>\n<agent>writer</agent>\n<status>completed</status>\n<result>ok</result>\n</agent-notification>";
  const wakeTurn = {
    id: 10,
    prompt: noticeOnly,
    status: "completed",
    metadata: {
      turn_origin: "wake",
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
      messages: [{ role: "user", content: noticeOnly }],
    },
  };
  assert.equal(canRewind(wakeTurn, { source: "original", running: false }), false);

  const unmarkedNoticeOnly = {
    id: 11,
    prompt: noticeOnly,
    status: "completed",
    metadata: { messages: [{ role: "user", content: noticeOnly }] },
  };
  assert.equal(canRewind(unmarkedNoticeOnly, { source: "original", running: false }), false);
});

test("rewind restores the owner's text without notification blocks", () => {
  const notice = "<agent-notification>\n<task-id>t1</task-id>\n<agent>writer</agent>\n<status>completed</status>\n<result>ok</result>\n</agent-notification>";
  const turnWithNotice = {
    id: 12,
    prompt: `${notice}\n\nContinue with step 2`,
    status: "completed",
    metadata: {
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
      messages: [{ role: "user", content: `${notice}\n\nContinue with step 2` }],
    },
  };
  assert.equal(canRewind(turnWithNotice, { source: "original", running: false }), true);
  const draft = rewindDraft({ source: "original", turns: [turnWithNotice] }, turnWithNotice);
  assert.equal(draft.text, "Continue with step 2");
  assert.equal(draft.divider.cut_preview, "Continue with step 2");
});
