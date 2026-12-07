import { stripNotices, wakeStatusDividerModel } from "./agent-notice.js";
import { rewindButton, rewindContextView } from "./rewind.js";
import { handoffDivider } from "./handoff-divider.js";
import { chatHref } from "../executions/routes.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { mountHeaderMenu } from "./header-menu.js";
import { confirmDialog } from "../../components/confirm.js";
import { errorLine } from "../../components/states.js";
import { runTargetLabel, executionsHref, handoffBlockedReason, replaceChatHash } from "./helpers.js";
import { formatBytes } from "./attachments.js";
import { TURN_EVENTS_STATE } from "./session-events.js";
import { buildWakeStatusDivider, renderHistoricalTurn } from "./timeline.js";
import { isCancelledTurn, partitionHistoryTurns } from "./turn-status.js";
import { turnStore } from "./turn-store.js";

import { chooseAlias, requestFields, runTarget, runTargetForModel, SELECTION_MODE } from "./selection/selection-model.js";

export function mountConversation(chat) {
  const titleNode = el("h1", { class: "chat-title" }, "New chat");
  const parentLink = el("a", { class: "chat-parent-link small", hidden: true });
  chat.titleWrap = el("div", { class: "chat-title-wrap" }, titleNode, parentLink);
  chat.showDelegatedFrom = (parent) => {
    parentLink.hidden = !parent;
    parentLink.textContent = parent ? `Delegated from ${parent}` : "";
    if (parent) parentLink.setAttribute("href", chatHref(parent));
    else parentLink.removeAttribute("href");
  };
  chat.settingsMeta = el("div", { class: "chips chat-header-settings", hidden: true });
  chat.execLink = el("a", { class: "btn btn-sm", hidden: true, href: "#/executions" }, "Executions");
  chat.deleting = false;

  // Fork / Handoff banner
  chat.handoffBanner = el("div", { class: "chat-handoff-banner", hidden: true, "aria-live": "polite" });
  chat.forkBlockedReason = null;
  let handoffRevision = 0;

  function effectiveTarget(target) {
    if (target?.mode !== SELECTION_MODE.ALIAS) return target;
    const alias = chooseAlias({}, chat.catalog, target.name);
    return { name: alias.model ?? target.name, place: alias.place ?? target.place ?? null };
  }
  const previousTarget = () => {
    if (chat.lastRunTarget) return effectiveTarget(chat.lastRunTarget);
    const target = runTargetForModel(chat.sessionLastModel, chat.catalog);
    // A reopened conversation's settings keep the connection its last turn asked for.
    if (target?.mode !== SELECTION_MODE.COMPOSE || chat.sessionConnection === undefined) return effectiveTarget(target);
    return { ...target, connection: chat.sessionConnection };
  };
  const selectedTarget = () => effectiveTarget(runTarget(chat.selection));
  // The connection asked for is part of the CLI session's resume key (a session cannot continue under another
  // account), so another one counts like another model. Null is the server's default; undefined is not known
  // (an alias brings its own).
  const connectionChanged = (previous, selected) => previous?.connection !== undefined && selected?.connection !== undefined
    && previous.connection !== selected.connection;
  const targetLabel = (target, withConnection = false) => {
    const label = runTargetLabel({ model_ref: target?.name }, chat.catalog) ?? "previous model";
    return withConnection ? `${label} · ${target?.connection ?? "default"}` : label;
  };

  chat.shouldForkOnSend = function() {
    if (!chat.conversationKey || !chat.turns.length) return false;
    if (chat.conversationKey.startsWith("import:")) return true;
    const previous = previousTarget();
    const selected = selectedTarget();
    return Boolean(previous && chat.requestModel()
      && (previous.name !== selected.name || previous.place !== selected.place || connectionChanged(previous, selected)));
  };

  chat.handoffPreviewBody = (fields = requestFields(chat.selection)) => ({
    source_conversation_key: chat.conversationKey,
    source_provider: chat.sourceProvider,
    source_runtime_session_id: chat.sourceRuntimeSessionId,
    ...fields,
  });

  chat.blockHandoff = (reason) => {
    handoffRevision += 1;
    chat.forkBlockedReason = reason;
    chat.handoffBanner.replaceChildren(errorLine(reason));
    chat.syncSendButton();
  };

  chat.syncHandoffBanner = async function() {
    const rev = ++handoffRevision;
    chat.forkBlockedReason = null;
    if (!chat.shouldForkOnSend()) {
      chat.handoffBanner.hidden = true;
      chat.handoffBanner.replaceChildren();
      chat.syncSendButton();
      return;
    }
    const isImport = chat.conversationKey.startsWith("import:");
    const [previous, selected] = [previousTarget(), selectedTarget()];
    const byConnection = connectionChanged(previous, selected);
    const summary = el("span", { class: "small" }, isImport
      ? `Imported conversation — sending will fork context onto ${targetLabel(selected)}.`
      : `Run target changed (${targetLabel(previous, byConnection)} → ${targetLabel(selected, byConnection)}) — sending will fork context into a new conversation.`);
    const detail = el("span", { class: "small muted mono" }, "Checking handoff…");
    chat.handoffBanner.replaceChildren(summary, detail);
    chat.handoffBanner.hidden = false;
    chat.scrollToBottomIfPinned?.();
    if (typeof api.handoffPreview !== "function") return;
    try {
      const preview = await api.handoffPreview(chat.handoffPreviewBody());
      if (!chat.isAlive() || rev !== handoffRevision) return;
      const blocked = handoffBlockedReason(preview);
      if (blocked !== null) {
        chat.forkBlockedReason = blocked;
        detail.replaceChildren(errorLine(blocked));
      } else {
        detail.textContent = `${preview.handoff_turns_included}/${preview.handoff_turns_total} turns · ${formatBytes(preview.preview_bytes)}${preview.handoff_truncated ? " · truncated" : ""}${preview.file_planned ? " · transcript file planned" : ""}`;
      }
      chat.syncSendButton();
    } catch {
      if (chat.isAlive() && rev === handoffRevision) detail.textContent = "";
    }
  };

  async function deleteConversation() {
    const key = chat.conversationKey;
    if (!key || chat.deleting) return;
    const confirmed = await confirmDialog({ title: "Delete this conversation?", confirmLabel: "Confirm delete" });
    if (!confirmed || !chat.isAlive() || chat.conversationKey !== key) return;
    chat.deleting = true;
    headerMenu.setBusy(true);
    chat.syncSendButton();
    chat.errorArea.replaceChildren();
    try {
      await api.deleteSession(key);
      turnStore.forget(key);
      if (chat.isAlive()) void chat.loadSessions();
      if (!chat.isAlive() || chat.conversationKey !== key) return;
      chat.deleting = false;
      replaceChatHash();
      chat.resetToNewChat();
    } catch (err) {
      if (chat.isAlive()) chat.errorArea.replaceChildren(errorLine(err.message));
    } finally {
      chat.deleting = false;
      headerMenu.setBusy(false);
      if (chat.isAlive()) chat.syncSendButton();
    }
  }

  const headerMenu = mountHeaderMenu({ onRename: renameConversation, onDelete: deleteConversation });
  chat.headerMenu = headerMenu.node;
  chat.registerMoveToProject = (handler) => headerMenu.registerMoveHandler(
    handler && (() => handler(chat.conversationKey)),
  );

  chat.updateHeader = function() {
    titleNode.textContent = chat.sessionTitle || (chat.conversationKey ? chat.conversationKey : "New chat");
    titleNode.className = chat.sessionTitle || !chat.conversationKey ? "chat-title" : "chat-title mono";
    chat.headerMenu.hidden = !chat.conversationKey;
    if (chat.headerMenu.hidden) headerMenu.close();
    chat.execLink.hidden = !chat.conversationKey;
    if (chat.conversationKey) {
      chat.execLink.setAttribute("href", executionsHref(chat.conversationKey, chat.sourceProvider, chat.sourceRuntimeSessionId));
    }
    const settingChips = [];
    const cwd = chat.selection.folder;
    if (chat.conversationKey && cwd) {
      settingChips.push(el("span", { class: "chip chat-cwd-chip", title: cwd }, `cwd: ${cwd}`));
    }
    if (chat.conversationKey && chat.selection.effort) {
      settingChips.push(el("span", { class: "chip" }, `effort: ${chat.selection.effort}`));
    }
    chat.settingsMeta.replaceChildren(...settingChips);
    chat.settingsMeta.hidden = settingChips.length === 0;
  };

  function renameConversation() {
    if (!chat.conversationKey) return;
    const input = el("input", {
      type: "text", class: "input", maxlength: 160, "aria-label": "Chat title",
      value: chat.sessionCustomTitle || chat.sessionTitle || "",
    });
    const save = el("button", { type: "submit", class: "btn btn-sm btn-primary" }, "Save");
    const cancel = el("button", { type: "button", class: "btn btn-sm" }, "Cancel");
    const form = el("form", { class: "chat-rename-form" }, input, save, cancel);
    const restore = () => { chat.titleWrap.replaceChildren(titleNode, parentLink); };
    cancel.addEventListener("click", restore);
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      save.disabled = cancel.disabled = input.disabled = true;
      try {
        const nextTitle = input.value.trim() || null;
        const saved = await api.setSessionTitle(chat.conversationKey, nextTitle);
        if (!chat.isAlive()) return;
        chat.sessionCustomTitle = saved.title;
        chat.sessionTitle = saved.title || chat.conversationKey;
        chat.updateHeader();
        restore();
        void chat.loadSessions();
      } catch (err) {
        if (chat.isAlive()) chat.errorArea.replaceChildren(errorLine(err.message));
        save.disabled = cancel.disabled = input.disabled = false;
      }
    });
    chat.titleWrap.replaceChildren(form, parentLink);
    input.focus();
  }

  // Messages area
  chat.errorArea = el("div", { class: "chat-error-area" });
  chat.messagesEl = el("div", { class: "chat-messages", role: "log", "aria-live": "off" });

  let pinnedToBottom = true;
  let pendingScrollRaf = null;
  let resizeObserver = null;

  function maxScrollTop() {
    if (typeof chat.messagesEl.scrollHeight !== "number") return 0;
    const clientHeight = typeof chat.messagesEl.clientHeight === "number" ? chat.messagesEl.clientHeight : 0;
    return Math.max(0, chat.messagesEl.scrollHeight - clientHeight);
  }

  // 一覧自体がスクロールしない (スマホ等でページがスクローラ) 場合はページ側の位置で判定する。
  function isPageNearBottom() {
    const page = globalThis.document?.scrollingElement;
    if (!page || typeof page.scrollHeight !== "number") return true;
    const viewport = typeof page.clientHeight === "number" ? page.clientHeight : 0;
    return page.scrollHeight - viewport - (page.scrollTop || 0) < 96;
  }

  function isNearBottom() {
    if (typeof chat.messagesEl.scrollHeight !== "number") return true;
    if (maxScrollTop() === 0) return isPageNearBottom();
    return maxScrollTop() - (chat.messagesEl.scrollTop || 0) < 96;
  }

  function applyScrollToBottom() {
    const max = maxScrollTop();
    chat.messagesEl.scrollTop = max;
    if (max === 0) {
      const lastMessage = chat.messagesEl.lastElementChild;
      if (lastMessage?.scrollIntoView) {
        lastMessage.style.scrollMarginBottom = `${chat.composerForm?.offsetHeight || 0}px`;
        lastMessage.scrollIntoView({ block: "end" });
      }
    }
  }

  function cancelPendingScroll() {
    if (pendingScrollRaf !== null && typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(pendingScrollRaf);
    }
    pendingScrollRaf = null;
  }

  // レイアウト確定やコンポーザ高さ変化の後にも最新メッセージが隠れないよう rAF で追従する。
  function scheduleScrollToBottom() {
    applyScrollToBottom();
    cancelPendingScroll();
    if (typeof globalThis.requestAnimationFrame === "function") {
      pendingScrollRaf = globalThis.requestAnimationFrame(() => {
        pendingScrollRaf = null;
        if (chat.isAlive() && pinnedToBottom) applyScrollToBottom();
      });
    }
  }

  chat.messagesEl.addEventListener("wheel", cancelPendingScroll);
  chat.messagesEl.addEventListener("touchstart", cancelPendingScroll);
  chat.messagesEl.addEventListener("pointerdown", cancelPendingScroll);
  function syncPinnedFromScroll() {
    if (pendingScrollRaf !== null) return;
    pinnedToBottom = isNearBottom();
  }
  chat.messagesEl.addEventListener("scroll", syncPinnedFromScroll);
  // ページがスクローラのときは window の scroll が唯一の手がかり。
  const onPageScroll = () => {
    if (maxScrollTop() === 0) syncPinnedFromScroll();
  };
  globalThis.addEventListener?.("scroll", onPageScroll, { passive: true });

  if (typeof globalThis.ResizeObserver === "function") {
    resizeObserver = new globalThis.ResizeObserver(() => {
      if (chat.isAlive() && pinnedToBottom) applyScrollToBottom();
    });
    resizeObserver.observe(chat.messagesEl);
    if (chat.composerForm) resizeObserver.observe(chat.composerForm);
  }

  chat.scrollToBottomIfPinned = function() {
    if (pinnedToBottom) scheduleScrollToBottom();
  };

  chat.scrollToBottom = function(force = false) {
    if (force) {
      pinnedToBottom = true;
      scheduleScrollToBottom();
      return;
    }
    if (pinnedToBottom || isNearBottom()) {
      pinnedToBottom = true;
      applyScrollToBottom();
    }
  };

  chat.conversationCleanup = function() {
    headerMenu.close();
    cancelPendingScroll();
    globalThis.removeEventListener?.("scroll", onPageScroll);
    resizeObserver?.disconnect();
    resizeObserver = null;
  };

  chat.renderWelcome = function() {
    chat.messagesEl.replaceChildren(el("div", { class: "chat-empty" },
      el("h2", { class: "chat-empty-title" }, "Start a conversation")));
    chat.refreshInsights?.();
  };

  const historicalViewsById = new Map();
  const historicalEntries = [];
  chat.conversationAgents = [];

  let wakeFooterNode = null;
  let wakeFooterSignature = null;

  chat.ensureWakeFooter = () => {
    if (!wakeFooterNode || !chat.conversationKey) return;
    if (chat.messagesEl.querySelector(".chat-empty")) return;
    chat.messagesEl.append(wakeFooterNode);
  };

  chat.setWakeFooter = (detail) => {
    const model = detail ? wakeStatusDividerModel(detail) : null;
    if (!model) {
      wakeFooterNode?.remove();
      wakeFooterNode = null;
      wakeFooterSignature = null;
      return;
    }
    const sig = `${model.isError ? "err" : "paused"}:${model.text}`;
    if (sig !== wakeFooterSignature) {
      const next = buildWakeStatusDivider(model);
      if (wakeFooterNode && chat.messagesEl.contains(wakeFooterNode)) {
        wakeFooterNode.replaceWith(next);
      }
      wakeFooterNode = next;
      wakeFooterSignature = sig;
    }
    chat.ensureWakeFooter();
  };

  chat.updateConversationAgents = (detail) => {
    chat.conversationAgents = Array.isArray(detail?.agents) ? detail.agents : [];
    for (const entry of historicalEntries) {
      entry.assistantNode?.syncAgents?.(chat.conversationAgents);
    }
    chat.syncLiveAgents?.(chat.conversationAgents);
    chat.setWakeFooter(detail);
  };

  // 遅延同期や turn_started 到着でライブレコードが既存の履歴ターンを引き継いだ場合、
  // 重複する履歴バブルとターンエントリを除去する。
  chat.reconcileLiveTurn = function(record) {
    if (!record || !chat.turns.length) return false;
    const { historicalTurns, ownedTurns } = partitionHistoryTurns(chat.turns, record);
    if (!ownedTurns.length) return false;
    const ownedSet = new Set(ownedTurns);
    const ownedPrompt = ownedTurns.map((t) => stripNotices(t.prompt)).find(Boolean);
    if (ownedPrompt && chat.conversationKey) {
      turnStore.hydratePrompt(chat.conversationKey, ownedPrompt);
    }
    const firstOwned = ownedTurns[0];
    if (firstOwned?.metadata?.turn_origin && !record.turnOrigin) {
      record.turnOrigin = firstOwned.metadata.turn_origin;
    }
    if (Array.isArray(firstOwned?.metadata?.wake_notices) && !record.wakeNotices) {
      record.wakeNotices = firstOwned.metadata.wake_notices;
    }
    chat.turns = historicalTurns;
    for (let i = historicalEntries.length - 1; i >= 0; i -= 1) {
      const entry = historicalEntries[i];
      if (!ownedSet.has(entry.turn)) continue;
      for (const node of entry.nodes) node.remove();
      if (entry.turn.id != null) historicalViewsById.delete(entry.turn.id);
      historicalEntries.splice(i, 1);
    }
    chat.sessionEvents?.setTurns(chat.turns);
    return true;
  };

  chat.hydrateHistoricalTurns = function() {
    if (!chat.sessionEvents) return;
    // DOM 高さが伸びる前に末尾追従状態を確認する。
    const shouldKeepBottom = pinnedToBottom || isNearBottom();
    let hydratedAny = false;
    for (const [turnId, node] of historicalViewsById) {
      const state = chat.sessionEvents.getTurnEventsState(turnId);
      if (state.status === TURN_EVENTS_STATE.LOADED && Array.isArray(state.items)) {
        if (node.hydrateEvents?.(state.items)) {
          hydratedAny = true;
        }
        const turn = chat.turns.find((t) => t.id === turnId);
        if (turn && isCancelledTurn(turn, state.items) && chat.conversationKey) {
          turnStore.reconcileStopped(chat.conversationKey, turnId);
        }
      }
    }
    if (hydratedAny && shouldKeepBottom) {
      pinnedToBottom = true;
      scheduleScrollToBottom();
    }
  };

  let dividerRecord = null;
  let dividerNode = null;
  chat.insertHandoffDivider = () => {
    if (!chat.handoff) return;
    if (dividerRecord !== chat.handoff) {
      dividerNode?.remove();
      const key = chat.conversationKey;
      dividerRecord = chat.handoff;
      dividerNode = handoffDivider(chat.handoff, async () => (await api.handoffTail(key)).tail);
    }
    if (!chat.messagesEl.contains(dividerNode)) {
      const context = chat.messagesEl.querySelector(".chat-rewind-context");
      if (context) context.after(dividerNode);
      else chat.messagesEl.prepend(dividerNode);
    }
  };

  chat.refreshRewindContext = () => {
    const current = chat.messagesEl.querySelector(".chat-rewind-context");
    current?.remove();
    if (chat.handoff?.kind === "rewind") {
      const context = rewindContextView(chat.rewindContext);
      if (context) chat.messagesEl.prepend(context);
    }
  };

  chat.renderTurns = function() {
    historicalViewsById.clear();
    historicalEntries.length = 0;
    if (!chat.turns.length && chat.handoff?.kind !== "rewind") {
      const active = chat.conversationKey ? turnStore.get(chat.conversationKey) : null;
      if (active) {
        chat.messagesEl.replaceChildren();
        chat.refreshInsights?.();
        return;
      }
      chat.renderWelcome();
      return;
    }
    const loadEvents = chat.sessionEvents
      ? (turnId) => chat.sessionEvents.loadTurnEvents(turnId)
      : null;
    const nodes = chat.turns.flatMap((turn) => {
      const cachedState = turn.id != null && chat.sessionEvents
        ? chat.sessionEvents.getTurnEventsState(turn.id)
        : null;
      const initialEvents = cachedState?.status === TURN_EVENTS_STATE.LOADED ? cachedState.items : null;
      if (isCancelledTurn(turn, initialEvents) && chat.conversationKey) {
        turnStore.reconcileStopped(chat.conversationKey, turn.id);
      }
      const rendered = renderHistoricalTurn(turn, {
        initialEvents,
        loadEvents,
        catalog: chat.catalog,
        agents: chat.conversationAgents,
      });
      const action = rewindButton(chat, turn);
      const userNode = rendered.find((node) => node.className?.includes("chat-msg--user"));
      if (action) userNode?.append(action);
      const assistantNode = rendered[rendered.length - 1];
      historicalEntries.push({ turn, nodes: rendered, assistantNode });
      if (turn.id != null && assistantNode?.hydrateEvents) {
        historicalViewsById.set(turn.id, assistantNode);
      }
      return rendered;
    });
    pinnedToBottom = true;
    const context = chat.handoff?.kind === "rewind" ? rewindContextView(chat.rewindContext) : null;
    chat.messagesEl.replaceChildren(...(context ? [context] : []), ...nodes);
    chat.insertHandoffDivider();
    chat.ensureWakeFooter();
    scheduleScrollToBottom();
    chat.refreshInsights?.();
  };

  chat.resetToNewChat = function(settings) {
    chat.conversationKey = null;
    chat.handoff = null;
    chat.rewindContext = [];
    chat.rewindDraft = null;
    chat.pendingHandoff = null;
    dividerRecord = null;
    dividerNode = null;
    chat.sourceProvider = null;
    chat.sourceRuntimeSessionId = null;
    chat.showDelegatedFrom(null);
    chat.sessionTitle = null;
    chat.sessionCustomTitle = null;
    chat.sessionLastModel = null;
    chat.sessionConnection = undefined;
    chat.lastRunTarget = null;
    chat.conversationAgents = [];
    chat.setWakeFooter(null);
    chat.turns = [];
    chat.attachments = [];
    chat.selection = chat.initialSelection(settings);
    chat.resetSettingsBaseline();
    turnStore.setOpenConversation(null);
    chat.bindLiveTurn?.(null);
    chat.resetPanels?.();
    chat.errorArea.replaceChildren();
    chat.renderAttachments();
    chat.syncSelectionRow();
    chat.updateHeader();
    chat.renderWelcome();
    void chat.syncHandoffBanner();
    chat.renderSessionList();
    chat.syncSendButton();
    chat.textarea.focus();
  };

}
