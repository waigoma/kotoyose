import { noticeDividerModel, stripNotices } from "./agent-notice.js";
import { rewindButton } from "./rewind.js";
import { rewindFields } from "./rewind-model.js";
import { forkFields } from "./handoff-divider-model.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import { runTargetLabel, derivePromptTitle, handoffBlockedReason, newConversationKey, replaceChatHash, savePreferredModel } from "./helpers.js";
import { composeOutgoingContent } from "./attachments.js";
import { buildApprovalCard, buildNoticeDivider, buildToolTimeline } from "./timeline.js";
import { requestFields, runTarget, validateSelection } from "./selection/selection-model.js";
import { turnStore, TURN_STATUS, isLiveTurnStatus } from "./turn-store.js";

/** Clear the composer after a message is taken from it. */
function clearComposer(chat) {
  chat.attachments = [];
  chat.textarea.value = "";
  chat.fitTextarea?.();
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

function turnMetaRow({ model, resolvedModel, usage, elapsed, sessionEvent }) {
  return rowMeta([
    [model, resolvedModel].filter((name, index, all) => name && !name.startsWith("adhoc:") && all.indexOf(name) === index).join(" → ") || null,
    usage ? el("span", { class: "mono" }, tokenPair(usage.prompt_tokens, usage.completion_tokens)) : null,
    el("span", { class: "mono" }, durationLabel(elapsed)),
    sessionEvent ? el("span", { class: "place-tag" }, sessionEvent) : null,
  ]);
}

function startTurn(conversationKey, fields, content, prompt, attachments, title) {
  turnStore.start({
    conversationKey,
    body: { ...fields, stream: true, messages: [{ role: "user", content }] },
    prompt,
    attachments,
    title,
  });
}

async function runForkTurn(chat, rawText) {
  const selection = chat.selection;
  const sourceKey = chat.conversationKey;
  const fields = requestFields(selection);
  const previewBody = chat.handoffPreviewBody(fields);
  const attachments = chat.attachments.slice();
  const draft = chat.textarea.value;

  chat.closeSelectionPopup?.();
  chat.forking = true;
  chat.syncSendButton();
  chat.errorArea.replaceChildren();

  const stillOnSource = () => chat.isAlive() && chat.conversationKey === sourceKey;
  try {
    const preview = await api.handoffPreview(previewBody);
    if (!stillOnSource()) return;
    const blocked = handoffBlockedReason(preview);
    if (blocked !== null) {
      if (chat.selection === selection) chat.blockHandoff(blocked);
      return;
    }

    const key = newConversationKey();
    const content = composeOutgoingContent(rawText, attachments);
    const title = derivePromptTitle(rawText) || key;
    chat.attachments = chat.attachments.filter((item) => !attachments.includes(item));
    if (chat.textarea.value === draft) {
      chat.textarea.value = "";
      chat.fitTextarea?.();
    }
    chat.renderAttachments();
    turnStore.setOpenConversation(key);
    startTurn(key, forkFields(fields, previewBody), content, rawText, attachments, title);

    chat.conversationKey = key;
    chat.handoff = null;
    chat.rewindContext = [];
    chat.pendingHandoff = key;
    chat.sourceProvider = null;
    chat.sourceRuntimeSessionId = null;
    chat.sessionLastModel = fields.model;
    chat.lastRunTarget = runTarget(selection);
    savePreferredModel(chat.lastRunTarget.name);
    chat.resetSettingsBaseline(selection);
    chat.sessionTitle = title;
    chat.sessionCustomTitle = null;
    chat.turns = [];
    chat.sessionEvents?.setTurns(chat.turns);
    chat.messagesEl.replaceChildren();
    replaceChatHash(key);
    chat.updateHeader();
    chat.bindLiveTurn(key);
    chat.renderSessionList?.();
    chat.scrollToBottom(true);
    void chat.syncHandoffBanner();
    void chat.loadSessions();
  } catch (err) {
    if (stillOnSource()) chat.errorArea.replaceChildren(errorLine(err.message));
  } finally {
    chat.forking = false;
    if (chat.isAlive()) {
      chat.syncSendButton();
      chat.textarea.focus();
    }
  }
}

function createTurnView(chat, conversationKey, record) {
  const timeline = buildToolTimeline();
  const approvalsWrap = el("div", { class: "chat-approvals-wrap" });
  const bodyWrap = el("div", { class: "chat-msg-bubble" });
  const metaWrap = el("div", { class: "chat-msg-meta" });
  const target = el("div", { class: "chat-run-target small muted", hidden: true });
  const assistantNode = el("article", { class: "chat-msg chat-msg--assistant" },
    target, timeline.node, approvalsWrap, bodyWrap, metaWrap);
  const cleanPrompt = stripNotices(record.prompt || "");
  const userNode = cleanPrompt || record.attachments?.length
    ? userMessage(cleanPrompt, record.attachments || [])
    : null;
  const initialDivider = noticeDividerModel(record);
  const initialNoticeNode = initialDivider ? buildNoticeDivider(initialDivider) : null;
  let renderedNoticeKey = initialDivider ? `${initialDivider.tone}:${initialDivider.text}` : null;
  let latestAgents = Array.isArray(chat.conversationAgents) ? chat.conversationAgents : null;

  return {
    record,
    noticeNode: initialNoticeNode,
    userNode,
    assistantNode,
    timeline,
    approvalsWrap,
    bodyWrap,
    metaWrap,
    renderedEventCount: 0,
    renderedApprovals: new Map(),
    renderedText: null,
    renderedThinking: "",
    showingThinkingPlaceholder: false,
    autoOpenedActivity: false,
    wasLive: isLiveTurnStatus(record.status),
    finalized: false,
    syncAgents(nextAgents) {
      latestAgents = Array.isArray(nextAgents) ? nextAgents : null;
      timeline.syncAgents(latestAgents);
    },
    sync(nextRecord) {
      const nextDivider = noticeDividerModel(nextRecord);
      const nextNoticeKey = nextDivider ? `${nextDivider.tone}:${nextDivider.text}` : null;
      if (nextNoticeKey !== renderedNoticeKey) {
        renderedNoticeKey = nextNoticeKey;
        const nextNode = nextDivider ? buildNoticeDivider(nextDivider) : null;
        if (this.noticeNode && nextNode) {
          this.noticeNode.replaceWith(nextNode);
          this.noticeNode = nextNode;
        } else if (this.noticeNode && !nextNode) {
          this.noticeNode.remove();
          this.noticeNode = null;
        } else if (!this.noticeNode && nextNode) {
          this.noticeNode = nextNode;
          const anchor = this.userNode || this.assistantNode;
          anchor.before(nextNode);
        }
      }
      const label = runTargetLabel(nextRecord.runTarget, chat.catalog);
      target.textContent = label ?? "";
      target.hidden = !label;
      if ((nextRecord.thinking || "") !== this.renderedThinking) {
        this.renderedThinking = nextRecord.thinking || "";
        timeline.setThinking(this.renderedThinking);
      }

      while (this.renderedEventCount < nextRecord.events.length) {
        const addedRow = timeline.addEvent(nextRecord.events[this.renderedEventCount++]);
        if (addedRow && !this.autoOpenedActivity) {
          this.autoOpenedActivity = true;
          timeline.autoOpen();
        }
      }
      if (latestAgents) timeline.syncAgents(latestAgents);

      for (const approval of nextRecord.approvals) {
        if (!approval?.request_id) continue;
        const existingCard = this.renderedApprovals.get(approval.request_id);
        if (existingCard) {
          if (approval.decision) existingCard.syncDecision?.(approval.decision);
          continue;
        }
        // Live Console turns are started and restored through the admin-only turn routes.
        const card = buildApprovalCard(approval,
          (id, decision) => turnStore.decideApproval(conversationKey, id, decision));
        this.renderedApprovals.set(approval.request_id, card);
        approvalsWrap.append(card);
      }

      const live = isLiveTurnStatus(nextRecord.status);
      if (live) this.wasLive = true;

      const isThinkingStreaming = live && Boolean(this.renderedThinking) && !nextRecord.text && timeline.count() === 0;
      timeline.setThinkingState(isThinkingStreaming ? "streaming" : "idle");

      if (nextRecord.text && nextRecord.text !== this.renderedText) {
        this.renderedText = nextRecord.text;
        this.showingThinkingPlaceholder = false;
        bodyWrap.replaceChildren(renderMarkdown(nextRecord.text));
      } else if (live && !nextRecord.text) {
        if (this.renderedThinking || timeline.count() > 0) {
          if (this.showingThinkingPlaceholder) {
            this.showingThinkingPlaceholder = false;
            bodyWrap.replaceChildren();
          }
        } else if (!this.showingThinkingPlaceholder) {
          this.showingThinkingPlaceholder = true;
          bodyWrap.replaceChildren(el("span", { class: "muted small" }, "Thinking…"));
        }
      }

      if (!live && !this.finalized) {
        this.finalized = true;
        this.showingThinkingPlaceholder = false;
        timeline.setThinkingState("idle");
        if (nextRecord.status === TURN_STATUS.FAILED) {
          const line = errorLine(nextRecord.error || "Turn failed");
          if (nextRecord.text) bodyWrap.append(line);
          else bodyWrap.replaceChildren(line);
        } else if (nextRecord.status === TURN_STATUS.STOPPED) {
          if (nextRecord.text) bodyWrap.append(el("p", { class: "muted small chat-stopped-note" }, "Stopped"));
          else bodyWrap.replaceChildren(el("span", { class: "muted small" }, "Stopped"));
        } else if (!nextRecord.text) {
          bodyWrap.replaceChildren(el("span", { class: "muted small" }, "(empty response)"));
        }
        timeline.finalizeTurn(nextRecord.status);
        if (latestAgents) timeline.syncAgents(latestAgents);
        if (timeline.count() > 0) timeline.autoCollapse();
        if (nextRecord.model) chat.sessionLastModel = nextRecord.model;
        const startMs = typeof nextRecord.startedAt === "number" ? nextRecord.startedAt : Date.now();
        const endMs = typeof nextRecord.finishedAt === "number" ? nextRecord.finishedAt : Date.now();
        const elapsed = Math.max(0, endMs - startMs);
        const meta = turnMetaRow({
          model: label ? null : nextRecord.model,
          resolvedModel: label ? null : nextRecord.resolvedModel,
          usage: nextRecord.usage,
          elapsed,
          sessionEvent: nextRecord.sessionEvent,
        });
        metaWrap.replaceChildren(...[meta].filter(Boolean));
        if (!isAlreadyInHistory(chat, nextRecord)) {
          const completedTurn = {
            id: nextRecord.interactionId ?? null,
            _turnRecord: nextRecord,
            prompt: stripNotices(nextRecord.prompt || ""),
            attachments: nextRecord.attachments,
            response: nextRecord.text || "",
            model: nextRecord.model || null,
            metadata: {
              ...(nextRecord.turnOrigin ? { turn_origin: nextRecord.turnOrigin } : {}),
              ...(Array.isArray(nextRecord.wakeNotices) && nextRecord.wakeNotices.length
                ? { wake_notices: nextRecord.wakeNotices }
                : {}),
            },
            tokens_in: nextRecord.usage?.prompt_tokens ?? null,
            tokens_out: nextRecord.usage?.completion_tokens ?? null,
            usage: nextRecord.usage ?? null,
            context_breakdown: nextRecord.contextBreakdown ?? null,
            started_at: nextRecord.startedAt ?? null,
            first_token_at: nextRecord.firstTokenAt ?? null,
            finished_at: nextRecord.finishedAt ?? null,
            latency_ms: elapsed,
            status: nextRecord.status,
            error_message: nextRecord.error || null,
          };
          chat.turns.push(completedTurn);
          const rewind = rewindButton(chat, completedTurn);
          if (rewind) this.userNode?.append(rewind);
          chat.sessionEvents?.pushTurn(completedTurn);
        }
        if (this.wasLive) void chat.loadSessions();
      }
      chat.scrollToBottom();
    },
  };
}

function isAlreadyInHistory(chat, record) {
  if (!record || isLiveTurnStatus(record.status)) return false;
  return chat.turns.some((turn) => (
    turn._turnRecord === record
    || (record.interactionId != null && turn.id === record.interactionId)
  ));
}

export function mountStream(chat) {
  let unsubscribe = null;
  let boundConversationKey = null;
  let activeView = null;
  let lastInsightsRecord = null;
  let lastInsightsVersion = null;

  chat.forking = false;
  chat.isStreaming = () => chat.forking || Boolean(chat.conversationKey && isLiveTurnStatus(turnStore.get(chat.conversationKey)?.status));
  chat.isStopping = () => Boolean(chat.conversationKey && turnStore.get(chat.conversationKey)?.cancelling);
  chat.stopStream = async () => {
    if (!chat.conversationKey || chat.forking) return;
    // The store reports cancellation failures through the conversation subscription.
    await turnStore.stop(chat.conversationKey).catch(() => {});
  };
  chat.syncLiveAgents = (agents) => {
    activeView?.syncAgents?.(agents);
  };

  function maybeRefreshInsights(record, force = false) {
    const version = typeof record?.insightsVersion === "number" ? record.insightsVersion : null;
    if (
      force
      || record !== lastInsightsRecord
      || version === null
      || version !== lastInsightsVersion
    ) {
      lastInsightsRecord = record;
      lastInsightsVersion = version;
      chat.refreshInsights?.();
    }
  }

  let cancelErrorLine = null;

  function renderCancelError(message) {
    if (message && cancelErrorLine && chat.errorArea.contains(cancelErrorLine) && cancelErrorLine.textContent === message) return;
    cancelErrorLine?.remove();
    cancelErrorLine = message ? errorLine(message) : null;
    if (cancelErrorLine) chat.errorArea.append(cancelErrorLine);
  }

  function renderRecord(conversationKey, record) {
    if (!chat.isAlive() || chat.conversationKey !== conversationKey || !record || record._unstreamed) return;
    if (chat.pendingHandoff === conversationKey && (!isLiveTurnStatus(record.status) || (record.turnId && chat.handoff?.kind !== "rewind"))) {
      chat.pendingHandoff = null;
      void api.sessionDetail(conversationKey).then((detail) => {
        if (!chat.isAlive() || chat.conversationKey !== conversationKey) return;
        if (detail.handoff) {
          chat.handoff = detail.handoff;
          chat.rewindContext = detail.rewind_context ?? [];
          chat.refreshRewindContext?.();
        }
        chat.insertHandoffDivider?.();
      }).catch(() => {});
    }
    renderCancelError(record.cancelError);
    chat.reconcileLiveTurn?.(record);
    if (isAlreadyInHistory(chat, record)) {
      maybeRefreshInsights(record);
      chat.syncSendButton();
      return;
    }
    let created = false;
    if (!activeView || activeView.record !== record || !chat.messagesEl.contains(activeView.assistantNode)) {
      if (!chat.turns.length && !activeView && chat.handoff?.kind !== "rewind") chat.messagesEl.replaceChildren();
      activeView = createTurnView(chat, conversationKey, record);
      chat.messagesEl.append(...[activeView.noticeNode, activeView.userNode, activeView.assistantNode].filter(Boolean));
      chat.ensureWakeFooter?.();
      chat.insertHandoffDivider?.();
      created = true;
    }
    const wasFinalized = activeView.finalized;
    activeView.sync(record);
    const justFinalized = !wasFinalized && activeView.finalized;
    maybeRefreshInsights(record, created || justFinalized);
    chat.syncSendButton();
  }

  chat.bindLiveTurn = function(conversationKey) {
    const existing = conversationKey ? turnStore.get(conversationKey) : null;
    const sameSubscription = Boolean(unsubscribe && boundConversationKey === conversationKey);
    const keepView = Boolean(
      activeView
      && existing
      && activeView.record === existing
      && chat.messagesEl.contains(activeView.assistantNode),
    );
    if (!sameSubscription && unsubscribe) {
      unsubscribe();
      unsubscribe = null;
      boundConversationKey = null;
    }
    if (!keepView) {
      activeView = null;
    }
    if (!existing) renderCancelError(null);
    if (!conversationKey) {
      lastInsightsRecord = null;
      lastInsightsVersion = null;
      chat.syncSendButton();
      return;
    }
    if (existing) renderRecord(conversationKey, existing);
    if (!sameSubscription) {
      boundConversationKey = conversationKey;
      unsubscribe = turnStore.subscribe(conversationKey, (record) => renderRecord(conversationKey, record));
    }
  };

  chat.streamCleanup = function() {
    renderCancelError(null);
    if (unsubscribe) {
      unsubscribe();
      unsubscribe = null;
      boundConversationKey = null;
    }
    activeView = null;
    lastInsightsRecord = null;
    lastInsightsVersion = null;
  };

  chat.submitMessage = async function() {
    if (chat.loadingSelection || chat.isStreaming() || chat.forkBlockedReason != null) return;
    const rawText = chat.textarea.value.trim();
    if (!rawText && !chat.attachments.length) return;
    if (!chat.requestModel() || validateSelection(chat.selection, chat.catalog).length) return;
    if (chat.shouldForkOnSend()) {
      await runForkTurn(chat, rawText);
      return;
    }
    const currentAttachments = chat.attachments.slice();
    const content = composeOutgoingContent(rawText, currentAttachments);
    // What this send asks for: a later change of model, place or connection forks from it.
    chat.lastRunTarget = runTarget(chat.selection);
    if (!chat.conversationKey) {
      chat.conversationKey = newConversationKey();
      chat.resetSettingsBaseline();
      savePreferredModel(chat.lastRunTarget.name);
      chat.sessionTitle = derivePromptTitle(rawText) || chat.conversationKey;
      replaceChatHash(chat.conversationKey);
    }
    turnStore.setOpenConversation(chat.conversationKey);
    chat.updateHeader();
    if (!chat.turns.length && !chat.rewindDraft) chat.messagesEl.replaceChildren();

    clearComposer(chat);
    chat.setWakeFooter?.(null);
    chat.closeSelectionPopup?.();
    chat.errorArea.replaceChildren();

    // Bind subscription BEFORE turnStore.start() so start() emits directly into one TurnView (no duplicate view).
    chat.bindLiveTurn(chat.conversationKey);

    const fields = rewindFields(requestFields(chat.selection), chat.rewindDraft);
    if (chat.rewindDraft) {
      chat.pendingHandoff = chat.conversationKey;
      chat.rewindDraft = null;
    }
    startTurn(chat.conversationKey, fields, content, rawText,
      currentAttachments, chat.sessionTitle);
    chat.renderSessionList?.();
    chat.scrollToBottom(true);
    chat.syncSendButton();
  };
}
