import assert from "node:assert/strict";
import { test } from "node:test";
import { noticeDividerModel, stripNotices, wakeStatusDividerModel } from "./agent-notice.js";

const noticeXml = (id, agent, status, body = "Done") => [
  "<agent-notification>",
  `<task-id>${id}</task-id>`,
  `<agent>${agent}</agent>`,
  `<conversation-id>delegate-${id}</conversation-id>`,
  `<status>${status}</status>`,
  status === "completed" ? `<result>${body}</result>` : `<error>${body}</error>`,
  "</agent-notification>",
].join("\n");

test("stripNotices removes every notification block and keeps the owner's text", () => {
  assert.equal(stripNotices(null), "");
  assert.equal(stripNotices(""), "");
  assert.equal(stripNotices(noticeXml("t1", "writer", "completed", "ok")), "");
  assert.equal(
    stripNotices(`${noticeXml("t1", "writer", "completed")}\n\n${noticeXml("t2", "reviewer", "failed", "boom")}`),
    "",
  );
  assert.equal(
    stripNotices(`${noticeXml("t1", "writer", "completed")}\n\nPlease continue.\n\nSecond line.`),
    "Please continue.\n\nSecond line.",
  );
  assert.equal(
    stripNotices(`${noticeXml("t1", "writer", "completed")}\n\n${noticeXml("t2", "reviewer", "completed")}\n\nShip it`),
    "Ship it",
  );
  assert.equal(stripNotices("Plain owner text\n\nWith paragraphs"), "Plain owner text\n\nWith paragraphs");
});

test("the divider names one or several finished agents", () => {
  assert.equal(noticeDividerModel({ prompt: "Hello" }), null);

  const singleWake = noticeDividerModel({
    metadata: {
      turn_origin: "wake",
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
    },
  });
  assert.equal(singleWake.wake, true);
  assert.match(singleWake.text, /writer/);
  assert.match(singleWake.text, /completed/);
  assert.match(singleWake.text, /auto-resumed/i);

  const failedWake = noticeDividerModel({
    turn_origin: "wake",
    wake_notices: [{ task_id: "t2", agent: "tester", status: "failed" }],
  });
  assert.match(failedWake.text, /tester/);
  assert.match(failedWake.text, /failed/);

  const cancelledWake = noticeDividerModel({
    turn_origin: "wake",
    wake_notices: [{ task_id: "t3", agent: "tester", status: "cancelled" }],
  });
  assert.match(cancelledWake.text, /tester/);
  assert.match(cancelledWake.text, /cancelled/);

  const multiWake = noticeDividerModel({
    metadata: {
      turn_origin: "wake",
      wake_notices: [
        { task_id: "t1", agent: "writer", status: "completed" },
        { task_id: "t2", agent: "reviewer", status: "completed" },
      ],
    },
  });
  assert.equal(multiWake.wake, true);
  assert.match(multiWake.text, /2 agents/);
  assert.match(multiWake.text, /completed/);

  const attachedSend = noticeDividerModel({
    metadata: {
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
    },
  });
  assert.equal(attachedSend.wake, false);
  assert.match(attachedSend.text, /writer/);
  assert.match(attachedSend.text, /Sent with/);

  const attachedMulti = noticeDividerModel({
    wake_notices: [
      { task_id: "t1", agent: "writer", status: "completed" },
      { task_id: "t2", agent: "reviewer", status: "completed" },
    ],
  });
  assert.equal(attachedMulti.wake, false);
  assert.match(attachedMulti.text, /2 agents/);

  const paused = wakeStatusDividerModel({ chain: { count: 30, limit: 30, stopped: true }, wake_error: null });
  assert.equal(paused.isError, false);
  assert.match(paused.text, /30/);
  assert.match(paused.text, /Reply to continue/i);

  const errored = wakeStatusDividerModel({ chain: { count: 1, limit: 30, stopped: false }, wake_error: "Alias missing" });
  assert.equal(errored.isError, true);
  assert.match(errored.text, /Alias missing/);
});
