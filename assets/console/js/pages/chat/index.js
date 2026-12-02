// Thin composition root for the Console Chat page.
// Session turn assembly, bounded event caching, and metric aggregation live in ./session-events.js.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine, loadingState } from "../../components/states.js";
import { mountContextPanel } from "./context-panel.js";
import { parseRoute, pickInitialModel } from "./helpers.js";
import { mountSidebar } from "./sidebar.js";
import { mountComposer } from "./composer.js";
import { mountConversation } from "./conversation.js";
import { createSessionEventsStore } from "./session-events.js";
import { mountStatusBar } from "./status-bar.js";
import { mountStream } from "./stream.js";
import { mountTabs } from "./tabs.js";
import { mountTrajectory } from "./trajectory.js";
import { isInProgressInteraction, partitionHistoryTurns } from "./turn-status.js";
import { turnStore } from "./turn-store.js";

export async function renderChat(main, { config, rest }) {
  const chat = { main, config, rest };
  main.classList.add("main--wide", "main--chat");
  const initialRoute = parseRoute(rest);

  let disposed = false;
  let lastEventsError = null;

  chat.conversationKey = initialRoute.conversationKey;
  chat.sourceProvider = initialRoute.provider;
  chat.sourceRuntimeSessionId = initialRoute.runtimeSessionId;
  chat.sessionTitle = null;
  chat.sessionCustomTitle = null;
  chat.turns = [];
  chat.sessionLastModel = null;
  chat.attachments = [];
  chat.cwdValue = "";
  chat.effortValue = "";
  chat.isAlive = () => !disposed && main.isConnected;
  chat.sessionEvents = createSessionEventsStore();

  const sidebar = mountSidebar(chat);
  mountComposer(chat);
  mountConversation(chat);
  mountStream(chat);

  const trajectory = mountTrajectory();
  const contextPanel = mountContextPanel();
  const statusBar = mountStatusBar();

  let tabs;
  chat.refreshInsights = () => {
    if (!chat.isAlive() && main.children.length === 0) return;
    const metrics = chat.sessionEvents.getMetrics(chat.conversationKey);
    statusBar.update(metrics);
    if (tabs?.activeTab() === "trajectory") trajectory.update(metrics.turnSummaries);
    if (tabs?.activeTab() === "context") contextPanel.update(metrics);
    if (metrics.eventsError !== lastEventsError) {
      lastEventsError = metrics.eventsError;
      if (lastEventsError) {
        chat.errorArea.replaceChildren(errorLine(`Could not load turn events: ${lastEventsError}`));
      } else {
        chat.errorArea.replaceChildren();
      }
    }
  };

  const unsubscribeSessionEvents = chat.sessionEvents.subscribe(() => {
    if (!chat.isAlive()) return;
    chat.hydrateHistoricalTurns?.();
    chat.refreshInsights();
  });

  tabs = mountTabs(chat, {
    panels: {
      chat: chat.messagesEl,
      trajectory: trajectory.node,
      context: contextPanel.node,
    },
    onChange(tabId) {
      chat.refreshInsights();
      if (tabId === "chat") {
        chat.scrollToBottomIfPinned?.();
      } else if (tabId === "trajectory" || tabId === "context") {
        void chat.sessionEvents.ensureAllEvents();
      }
    },
  });

  chat.resetPanels = () => {
    lastEventsError = null;
    chat.sessionEvents.reset();
    trajectory.reset();
    tabs.reset();
    chat.refreshInsights();
  };

  const stage = el("section", { class: "card chat-stage", "aria-label": "Active conversation" },
    el("header", { class: "card-head chat-header" },
      el("div", { class: "chat-header-left" }, chat.titleWrap, chat.settingsMeta, chat.renameBtn),
      el("div", { class: "chat-header-right" }, chat.execLink, chat.deleteSlot)),
    tabs.tablist,
    chat.handoffBanner,
    chat.errorArea,
    tabs.panelsWrap,
    chat.composerForm,
    statusBar.node);

  main.replaceChildren(el("div", { class: "chat-layout" }, sidebar.node, stage));
  turnStore.setOpenConversation(chat.conversationKey);
  tabs.restore(chat.conversationKey);
  chat.syncCwdControls();
  chat.syncEffortControl();
  chat.updateHeader();
  chat.syncSendButton();
  chat.refreshInsights();

  sidebar.restore();
  const sessionsPromise = chat.loadSessions();
  const activeTurnsPromise = turnStore.syncActiveTurns({ knownSessionKeys: sessionsPromise });
  const tasks = [
    sessionsPromise,
    activeTurnsPromise,
  ];
  if (chat.conversationKey) {
    chat.messagesEl.replaceChildren(loadingState("Loading conversation…"));
    tasks.push((async () => {
      try {
        const detail = await api.sessionDetail(chat.conversationKey, {
          provider: chat.sourceProvider,
          runtimeSessionId: chat.sourceRuntimeSessionId,
        });
        if (!chat.isAlive()) return;
        const rawTurns = (detail && detail.turns) || [];
        // リロード直後など turnStore がまだ空で進行中ターンを含む場合、syncActiveTurns 完了を待ってから照合する。
        if (!turnStore.get(chat.conversationKey) && rawTurns.some(isInProgressInteraction)) {
          await activeTurnsPromise;
          if (!chat.isAlive()) return;
        }
        const liveRecord = turnStore.get(chat.conversationKey);
        const { historicalTurns, ownedTurns } = partitionHistoryTurns(rawTurns, liveRecord);
        const ownedPrompt = ownedTurns.find((t) => typeof t.prompt === "string" && t.prompt)?.prompt;
        if (ownedPrompt) {
          turnStore.hydratePrompt(chat.conversationKey, ownedPrompt);
        }
        chat.turns = historicalTurns;
        chat.sessionEvents.setTurns(chat.turns);
        chat.sessionTitle = detail?.title || null;
        chat.sessionCustomTitle = detail?.custom_title || null;
        chat.cwdValue = detail?.settings?.cwd || "";
        chat.effortValue = detail?.settings?.reasoning_effort || "";
        chat.sessionLastModel = [...rawTurns].reverse().find((t) => t.model)?.model
          || liveRecord?.model
          || null;
        const picked = pickInitialModel(config, rawTurns);
        if (picked) chat.modelSelect.value = picked;
        chat.syncCwdControls();
        chat.syncEffortControl();
        chat.updateHeader();
        chat.renderTurns();
        chat.bindLiveTurn(chat.conversationKey);
        chat.refreshInsights();
        void chat.sessionEvents.ensureAllEvents();
        await chat.syncHandoffBanner();
        chat.renderSessionList();
        chat.syncSendButton();
      } catch (err) {
        if (chat.isAlive()) {
          chat.messagesEl.replaceChildren(errorLine(`Could not load conversation: ${err.message}`));
          chat.bindLiveTurn(chat.conversationKey);
          chat.refreshInsights();
        }
      }
    })());
  } else {
    chat.renderWelcome();
  }
  await Promise.allSettled(tasks);

  return function cleanup() {
    unsubscribeSessionEvents();
    sidebar.cleanup();
    chat.conversationCleanup?.();
    chat.composerCleanup?.();
    chat.streamCleanup?.();
    turnStore.setOpenConversation(null);
    disposed = true;
  };
}
