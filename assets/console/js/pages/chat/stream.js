import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import { enc, newConversationKey } from "./helpers.js";
import { composeOutgoingContent } from "./attachments.js";
import { buildToolTimeline, buildApprovalCard } from "./timeline.js";

/** Put the conversation key in the address bar without adding a history entry. */
function replaceChatHash(conversationKey) {
  if (globalThis.history?.replaceState) {
    globalThis.history.replaceState(null, "", `#/chat/${enc(conversationKey)}`);
  }
}

/** Optional cwd / reasoning effort that every request carries. */
function applyRunOptions(chat, payload) {
  if (chat.cwdValue.trim()) payload.cwd = chat.cwdValue.trim();
  if (chat.effortValue) payload.reasoning_effort = chat.effortValue;
  return payload;
}

/** Clear the composer after a message is taken from it. */
function clearComposer(chat, { resetHeight = false } = {}) {
  chat.attachments = [];
  chat.textarea.value = "";
  if (resetHeight && chat.textarea.style) chat.textarea.style.height = "";
  chat.renderAttachments();
}

function userMessage(rawText, attachments = []) {
  return el("article", { class: "chat-msg chat-msg--user" },
    el("div", { class: "chat-msg-bubble" },
      attachments.length
        ? el("div", { class: "chips chat-msg-attachments" }, attachments.map((item) =>
          el("span", { class: "chip" }, item.name)))
        : null,
      rawText ? el("div", { class: "chat-msg-text" }, rawText) : null));
}

/** Release the composer once a turn ends, if the page is still showing this chat. */
function finishTurn(chat) {
  if (!chat.isAlive()) return;
  chat.streaming = false;
  chat.syncSendButton();
  chat.textarea.focus();
}

async function runForkTurn(chat, rawText) {
  const outgoing = composeOutgoingContent(rawText, chat.attachments.slice());
  const promptText = typeof outgoing === "string" ? outgoing : rawText;
  const model = chat.modelSelect.value;

  clearComposer(chat);
  chat.streaming = true;
  chat.syncSendButton();
  chat.errorArea.replaceChildren();

  const pendingBody = el("div", { class: "chat-msg-bubble muted" }, "Forking conversation…");
  chat.messagesEl.append(
    el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" }, el("div", { class: "chat-msg-text" }, rawText))),
    el("article", { class: "chat-msg chat-msg--assistant" }, pendingBody));
  chat.scrollToBottom(true);

  try {
    const data = await api.continueSession(applyRunOptions(chat, {
      source_conversation_key: chat.conversationKey,
      source_provider: chat.sourceProvider,
      source_runtime_session_id: chat.sourceRuntimeSessionId,
      model,
      message: promptText,
    }));
    if (!chat.isAlive()) return;
    chat.conversationKey = data.conversation_key;
    chat.sourceProvider = null;
    chat.sourceRuntimeSessionId = null;
    chat.sessionLastModel = model;
    chat.sessionTitle = null;
    chat.sessionCustomTitle = null;
    replaceChatHash(chat.conversationKey);
    pendingBody.className = "chat-msg-bubble";
    pendingBody.replaceChildren(renderMarkdown(data.response || ""));
    chat.updateHeader();
    void chat.syncHandoffBanner();
    await chat.loadSessions();
  } catch (err) {
    if (chat.isAlive()) pendingBody.replaceChildren(errorLine(err.message || "Fork failed"));
  } finally {
    finishTurn(chat);
  }
}

/** Handle one parsed server-sent event payload: approvals, tool timeline entries, answer text, usage. */
function createEventHandler(chat, view, turn) {
  return (rawJson, eventName = "") => {
    if (!rawJson || rawJson === "[DONE]") return;
    let parsed;
    try { parsed = JSON.parse(rawJson); } catch { return; }
    if (parsed.error) throw new Error(parsed.error.message || "Chat stream failed");
    if (parsed.object === "kotoyose.event" || eventName === "kotoyose") {
      if (parsed.kind === "permission_request" && parsed.request_id) {
        view.approvalsWrap.append(buildApprovalCard(parsed, (id, decision) => api.decideChatApproval(id, decision)));
      } else {
        view.timeline.addEvent(parsed);
        view.timeline.open(true);
      }
      chat.scrollToBottom();
      return;
    }
    const delta = parsed.choices?.[0]?.delta?.content;
    if (typeof delta === "string" && delta) {
      turn.answerText += delta;
      view.bodyWrap.replaceChildren(renderMarkdown(turn.answerText));
      chat.scrollToBottom();
    }
    if (parsed.usage) turn.usage = parsed.usage;
  };
}

/** Read an SSE response body and pass each block's `data:` (and `event:`) to `onData`. */
async function readEventStream(response, onData) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  const handleBlock = (block) => {
    const lines = block.split("\n");
    const event = lines.find((line) => line.startsWith("event:"))?.slice(6).trim() || "";
    const data = lines.filter((line) => line.startsWith("data:")).map((line) => line.slice(5).replace(/^ /, "")).join("\n");
    onData(data, event);
  };
  while (true) {
    const { done, value } = await reader.read();
    buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
    buffer = buffer.replace(/\r\n/g, "\n");
    let splitIdx;
    while ((splitIdx = buffer.indexOf("\n\n")) !== -1) {
      handleBlock(buffer.slice(0, splitIdx));
      buffer = buffer.slice(splitIdx + 2);
    }
    if (done) break;
  }
  if (buffer.trim()) handleBlock(buffer);
}

function turnMetaRow({ model, resolvedModel, usage, elapsed, sessionEvent }) {
  return rowMeta([
    resolvedModel ? `${model} → ${resolvedModel}` : model,
    usage ? el("span", { class: "mono" }, tokenPair(usage.prompt_tokens, usage.completion_tokens)) : null,
    el("span", { class: "mono" }, durationLabel(elapsed)),
    sessionEvent ? el("span", { class: "place-tag" }, sessionEvent) : null,
  ]);
}

/** Show why the stream ended early: a user stop, or an error (kept below any text already received). */
function showStreamFailure(err, view, turn) {
  if (err && err.name === "AbortError") {
    if (!turn.answerText) view.bodyWrap.replaceChildren(el("span", { class: "muted small" }, "Stopped."));
    view.metaWrap.replaceChildren(el("span", { class: "small muted" }, "Generation stopped"));
    return;
  }
  const line = errorLine(err?.message || String(err));
  if (turn.answerText) view.bodyWrap.append(line);
  else view.bodyWrap.replaceChildren(line);
}

async function runStreamTurn(chat, rawText) {
  const currentAttachments = chat.attachments.slice();
  const content = composeOutgoingContent(rawText, currentAttachments);
  const model = chat.modelSelect.value;
  const isFresh = !chat.conversationKey;
  if (!chat.conversationKey) {
    chat.conversationKey = newConversationKey();
    chat.sessionTitle = rawText.split("\n")[0].slice(0, 80) || chat.conversationKey;
    replaceChatHash(chat.conversationKey);
    chat.updateHeader();
  }
  if (!chat.turns.length) chat.messagesEl.replaceChildren();

  clearComposer(chat, { resetHeight: true });
  chat.errorArea.replaceChildren();

  const view = {
    timeline: buildToolTimeline(),
    approvalsWrap: el("div", { class: "chat-approvals-wrap" }),
    bodyWrap: el("div", { class: "chat-msg-bubble" }, el("span", { class: "muted small" }, "Thinking…")),
    metaWrap: el("div", { class: "chat-msg-meta" }),
  };
  chat.messagesEl.append(
    userMessage(rawText, currentAttachments),
    el("article", { class: "chat-msg chat-msg--assistant" },
      view.timeline.node, view.approvalsWrap, view.bodyWrap, view.metaWrap));
  chat.scrollToBottom(true);

  const controller = new AbortController();
  chat.activeAbort = controller;
  chat.streaming = true;
  chat.syncSendButton();

  const startedAt = Date.now();
  const turn = { answerText: "", usage: null };
  const payload = applyRunOptions(chat, { model, stream: true, messages: [{ role: "user", content }] });

  try {
    const response = await api.chatStream(payload, {
      conversationKey: chat.conversationKey,
      events: true,
      approvals: true,
      signal: controller.signal,
    });
    const sessionEvent = response.headers?.get?.("x-session-event") || null;
    const resolvedModel = response.headers?.get?.("x-resolved-model") || null;
    await readEventStream(response, createEventHandler(chat, view, turn));
    if (!chat.isAlive()) return;
    if (!turn.answerText) view.bodyWrap.replaceChildren(el("span", { class: "muted small" }, "(empty response)"));
    if (view.timeline.count() > 0) view.timeline.open(false);
    chat.sessionLastModel = model;
    chat.turns.push({ prompt: rawText, response: turn.answerText, model: resolvedModel || model });
    const metaRow = turnMetaRow({ model, resolvedModel, usage: turn.usage, elapsed: Date.now() - startedAt, sessionEvent });
    view.metaWrap.replaceChildren(...[metaRow].filter(Boolean));
    if (isFresh) void chat.loadSessions();
  } catch (err) {
    if (!chat.isAlive()) return;
    showStreamFailure(err, view, turn);
  } finally {
    if (chat.activeAbort === controller) chat.activeAbort = null;
    finishTurn(chat);
  }
}

export function mountStream(chat) {
  chat.submitMessage = async function() {
    if (chat.streaming) return;
    const rawText = chat.textarea.value.trim();
    if (!rawText && !chat.attachments.length) return;
    if (!chat.modelSelect.value) return;
    if (chat.shouldForkOnSend()) {
      await runForkTurn(chat, rawText);
      return;
    }
    await runStreamTurn(chat, rawText);
  };
}
