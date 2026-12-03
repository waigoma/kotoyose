import assert from "node:assert/strict";
import { test as nodeTest } from "node:test";
import { installFakeDom, flush } from "./support/fake-dom.mjs";
import { withChatCatalog } from "./support/chat-catalog.mjs";
import { api } from "../assets/console/js/core/api.js";
import { el } from "../assets/console/js/core/dom.js";
import { renderChat } from "../assets/console/js/pages/chat/index.js";
import { buildToolTimeline } from "../assets/console/js/pages/chat/timeline.js";
import { buildToolRow } from "../assets/console/js/pages/chat/tool-row.js";
import { mergeToolEntry, normalizeToolEvent } from "../assets/console/js/pages/chat/tool-event.js";
import { turnStore } from "../assets/console/js/pages/chat/turn-store.js";
import { chatHref } from "../assets/console/js/pages/executions/routes.js";

installFakeDom();
globalThis.location = { hash: "#/chat", pathname: "/admin/ui", search: "" };
globalThis.history = { replaceState() {} };
const config = { aliases: { reviewer: { connection: "local", place: "local" } }, connections: { local: { driver: "claude" } } };
const test = withChatCatalog(nodeTest, api, config);
const progress = {
  object: "kotoyose.event", kind: "subagent_progress", id: "delegate:delegate-child",
  alias: "reviewer", status: "in_progress", summary: "Reviewing", conversation_key: "delegate-child",
};
const row = (event) => buildToolRow(mergeToolEntry({}, normalizeToolEvent(event)));
const link = (node, text) => node.all("a").find((item) => item.textContent === text);

test("delegate_row_links_to_child_session", () => {
  const timeline = buildToolTimeline();
  timeline.addEvent(progress);
  timeline.addEvent({ kind: "subagent_progress", payload: {
    id: progress.id, status: "completed", summary: "Reviewed",
  } });
  const [delegate, duplicate] = timeline.node.querySelectorAll("li");
  assert.equal(duplicate, undefined);
  assert.equal(link(delegate, "Open")?.getAttribute("href"), chatHref("delegate-child"));
  assert.match(delegate.textContent, /reviewer.*Reviewed.*completed/s);
  assert.equal(link(row({ ...progress, conversation_key: undefined }), "Open"), undefined);
});

test("compose_delegate_row_offers_save_as_alias_with_prefill_href", () => {
  const compose = { model: "codex/gpt-6.2-sol", place: "home", approval: "ask-all", effort: "high" };
  const delegate = row({ ...progress, compose });
  const href = link(delegate, "Save as alias")?.getAttribute("href");
  assert.ok(href?.startsWith("#/aliases/new?"));
  assert.deepEqual(JSON.parse(new URLSearchParams(href.split("?")[1]).get("compose")), compose);
  const spanText = (node, className) => node.all("span")
    .find((span) => span.className.split(" ").includes(className))?.textContent;
  assert.equal(spanText(delegate, "chat-activity-title"), "codex/gpt-6.2-sol · — · home · high");
  const withoutEffort = row({ ...progress, compose: { model: "codex/gpt-6.2-sol", place: "home" } });
  assert.equal(spanText(withoutEffort, "chat-activity-title"), "codex/gpt-6.2-sol · — · home");
  assert.equal(spanText(withoutEffort, "chat-tool-summary-text"), "Reviewing");
  assert.equal(spanText(withoutEffort, "state-chip"), "running");
});

async function mount(rest, detail) {
  turnStore._resetForTest();
  api.sessions = async () => ({ items: [], total: 0 });
  api.sessionDetail = async () => detail;
  api.interactionEvents = async () => ({ items: [] });
  api.chatTurns = async () => ({ turns: [] });
  const main = el("main");
  document.body.replaceChildren(main);
  const cleanup = await renderChat(main, { config, rest });
  return { main, cleanup };
}

test("delegate_row_shows_child_approval_card", async () => {
  const decisions = [];
  api.decideChatApproval = async (...args) => decisions.push(args);
  const frames = [progress, {
    object: "kotoyose.event", kind: "permission_request", request_id: "child-request",
    tool_call_id: "child-tool", tool_kind: "execute", title: "Run child tests",
  }];
  api.chatStream = async () => new Response(frames.map((frame) => `data: ${JSON.stringify(frame)}\n\n`).join("") + "data: [DONE]\n\n");
  const { main, cleanup } = await mount([], null);
  try {
    const composer = main.querySelectorAll("textarea")[0];
    composer.value = "Delegate this review";
    await composer.fire("input");
    await composer.fire("keydown", { key: "Enter", preventDefault() {} });
    await flush();
    const card = main.all("div").find((node) => node.getAttribute("aria-label") === "Tool approval request");
    assert.match(card?.textContent ?? "", /Run child tests/);
    await card.all("button").find((button) => button.textContent === "Allow once").fire("click");
    assert.deepEqual(decisions, [["child-request", "allow_once"]]);
    assert.doesNotMatch(card.textContent, /Approval required/);
    assert.equal(link(main, "Open")?.getAttribute("href"), chatHref("delegate-child"));
  } finally {
    cleanup();
  }
});

test("child_session_shows_back_link", async () => {
  const { main, cleanup } = await mount(["delegate-child"], {
    turns: [{ id: 1, prompt: "Review", response: "Reviewed", metadata: { parent_conversation_key: "chat:parent" } }],
  });
  try {
    assert.equal(link(main, "Delegated from chat:parent")?.getAttribute("href"), chatHref("chat:parent"));
  } finally {
    cleanup();
  }
});
