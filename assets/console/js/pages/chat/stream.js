import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import { enc, newConversationKey } from "./helpers.js";
import { composeOutgoingContent } from "./attachments.js";
import { buildToolTimeline, buildApprovalCard } from "./timeline.js";

export function mountStream(chat) {
  async function runForkTurn(rawText) {
    const currentAttachments = chat.attachments.slice();
    const outgoing = composeOutgoingContent(rawText, currentAttachments);
    const promptText = typeof outgoing === "string" ? outgoing : rawText;
    const model = chat.modelSelect.value;

    chat.attachments = [];
    chat.textarea.value = "";
    chat.renderAttachments();
    chat.streaming = true;
    chat.syncSendButton();
    chat.errorArea.replaceChildren();

    const userMsg = el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" }, el("div", { class: "chat-msg-text" }, rawText)));
    const pendingBody = el("div", { class: "chat-msg-bubble muted" }, "Forking conversation…");
    const assistantMsg = el("article", { class: "chat-msg chat-msg--assistant" }, pendingBody);
    chat.messagesEl.append(userMsg, assistantMsg);
    chat.scrollToBottom(true);

    try {
      const payload = {
        source_conversation_key: chat.conversationKey,
        source_provider: chat.sourceProvider,
        source_runtime_session_id: chat.sourceRuntimeSessionId,
        model,
        message: promptText,
      };
      if (chat.cwdValue.trim()) payload.cwd = chat.cwdValue.trim();
      if (chat.effortValue) payload.reasoning_effort = chat.effortValue;
      const data = await api.continueSession(payload);
      if (!chat.isAlive()) return;
      chat.conversationKey = data.conversation_key;
      chat.sourceProvider = null;
      chat.sourceRuntimeSessionId = null;
      chat.sessionLastModel = model;
      chat.sessionTitle = null;
      chat.sessionCustomTitle = null;
      if (globalThis.history?.replaceState) {
        globalThis.history.replaceState(null, "", `#/chat/${enc(chat.conversationKey)}`);
      }
      pendingBody.className = "chat-msg-bubble";
      pendingBody.replaceChildren(renderMarkdown(data.response || ""));
      chat.updateHeader();
      void chat.syncHandoffBanner();
      await chat.loadSessions();
    } catch (err) {
      if (chat.isAlive()) {
        pendingBody.replaceChildren(errorLine(err.message || "Fork failed"));
      }
    } finally {
      if (chat.isAlive()) {
        chat.streaming = false;
        chat.syncSendButton();
        chat.textarea.focus();
      }
    }
  }

  chat.submitMessage = async function() {
    if (chat.streaming) return;
    const rawText = chat.textarea.value.trim();
    if (!rawText && !chat.attachments.length) return;
    if (!chat.modelSelect.value) return;
    if (chat.shouldForkOnSend()) {
      await runForkTurn(rawText);
      return;
    }

    const currentAttachments = chat.attachments.slice();
    const content = composeOutgoingContent(rawText, currentAttachments);
    const model = chat.modelSelect.value;
    const isFresh = !chat.conversationKey;
    if (!chat.conversationKey) {
      chat.conversationKey = newConversationKey();
      chat.sessionTitle = rawText.split("\n")[0].slice(0, 80) || chat.conversationKey;
      if (globalThis.history?.replaceState) {
        globalThis.history.replaceState(null, "", `#/chat/${enc(chat.conversationKey)}`);
      }
      chat.updateHeader();
    }
    if (!chat.turns.length) chat.messagesEl.replaceChildren();

    chat.attachments = [];
    chat.textarea.value = "";
    if (chat.textarea.style) chat.textarea.style.height = "";
    chat.renderAttachments();
    chat.errorArea.replaceChildren();

    const userMsg = el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" },
        currentAttachments.length
          ? el("div", { class: "chips chat-msg-attachments" }, currentAttachments.map((item) =>
              el("span", { class: "chip" }, item.name)))
          : null,
        rawText ? el("div", { class: "chat-msg-text" }, rawText) : null));

    const timeline = buildToolTimeline();
    const approvalsWrap = el("div", { class: "chat-approvals-wrap" });
    const bodyWrap = el("div", { class: "chat-msg-bubble" }, el("span", { class: "muted small" }, "Thinking…"));
    const metaWrap = el("div", { class: "chat-msg-meta" });
    const assistantMsg = el("article", { class: "chat-msg chat-msg--assistant" },
      timeline.node, approvalsWrap, bodyWrap, metaWrap);

    chat.messagesEl.append(userMsg, assistantMsg);
    chat.scrollToBottom(true);

    const controller = new AbortController();
    chat.activeAbort = controller;
    chat.streaming = true;
    chat.syncSendButton();

    const startedAt = Date.now();
    let answerText = "";
    let usage = null;
    let sessionEvent = null;
    let resolvedModel = null;

    const payload = {
      model,
      stream: true,
      messages: [{ role: "user", content }],
    };
    if (chat.cwdValue.trim()) payload.cwd = chat.cwdValue.trim();
    if (chat.effortValue) payload.reasoning_effort = chat.effortValue;

    try {
      const response = await api.chatStream(payload, {
        conversationKey: chat.conversationKey,
        events: true,
        approvals: true,
        signal: controller.signal,
      });
      sessionEvent = response.headers?.get?.("x-session-event") || null;
      resolvedModel = response.headers?.get?.("x-resolved-model") || null;

      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";

      const handleData = (rawJson, eventName = "") => {
        if (!rawJson || rawJson === "[DONE]") return;
        let parsed;
        try { parsed = JSON.parse(rawJson); } catch { return; }
        if (parsed.error) {
          throw new Error(parsed.error.message || "Chat stream failed");
        }
        if (parsed.object === "kotoyose.event" || eventName === "kotoyose") {
          if (parsed.kind === "permission_request" && parsed.request_id) {
            const card = buildApprovalCard(parsed, (id, decision) => api.decideChatApproval(id, decision));
            approvalsWrap.append(card);
            chat.scrollToBottom();
          } else {
            timeline.addEvent(parsed);
            timeline.open(true);
            chat.scrollToBottom();
          }
          return;
        }
        const delta = parsed.choices?.[0]?.delta?.content;
        if (typeof delta === "string" && delta) {
          answerText += delta;
          bodyWrap.replaceChildren(renderMarkdown(answerText));
          chat.scrollToBottom();
        }
        if (parsed.usage) usage = parsed.usage;
      };

      const handleBlock = (block) => {
        const lines = block.split("\n");
        const event = lines.find((line) => line.startsWith("event:"))?.slice(6).trim() || "";
        const data = lines.filter((line) => line.startsWith("data:")).map((line) => line.slice(5).replace(/^ /, "")).join("\n");
        handleData(data, event);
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
      if (!chat.isAlive()) return;
      if (!answerText) bodyWrap.replaceChildren(el("span", { class: "muted small" }, "(empty response)"));
      if (timeline.count() > 0) timeline.open(false);
      chat.sessionLastModel = model;
      chat.turns.push({ prompt: rawText, response: answerText, model: resolvedModel || model });
      const elapsed = Date.now() - startedAt;
      const metaRow = rowMeta([
        resolvedModel ? `${model} → ${resolvedModel}` : model,
        usage ? el("span", { class: "mono" }, tokenPair(usage.prompt_tokens, usage.completion_tokens)) : null,
        el("span", { class: "mono" }, durationLabel(elapsed)),
        sessionEvent ? el("span", { class: "place-tag" }, sessionEvent) : null,
      ]);
      metaWrap.replaceChildren(...[metaRow].filter(Boolean));
      if (isFresh) void chat.loadSessions();
    } catch (err) {
      if (!chat.isAlive()) return;
      if (err && err.name === "AbortError") {
        if (!answerText) bodyWrap.replaceChildren(el("span", { class: "muted small" }, "Stopped."));
        metaWrap.replaceChildren(el("span", { class: "small muted" }, "Generation stopped"));
      } else {
        const msg = err?.message || String(err);
        if (answerText) bodyWrap.append(errorLine(msg));
        else bodyWrap.replaceChildren(errorLine(msg));
      }
    } finally {
      if (chat.activeAbort === controller) chat.activeAbort = null;
      if (chat.isAlive()) {
        chat.streaming = false;
        chat.syncSendButton();
        chat.textarea.focus();
      }
    }
  };

}
