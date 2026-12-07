// Thin composition root for the Console Chat page.
// Session turn assembly, bounded event caching, and metric aggregation live in ./session-events.js.

import { legacyHandoff } from "./handoff-divider-model.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine, loadingState } from "../../components/states.js";
import { mountContextPanel } from "./context-panel.js";
import { parseRoute, preferredModel } from "./helpers.js";
import { mountSidebar } from "./sidebar.js";
import { mountComposer } from "./composer.js";
import { mountConversation } from "./conversation.js";
import { createSessionEventsStore } from "./session-events.js";
import { mountStatusBar } from "./status-bar.js";
import { mountStream } from "./stream.js";
import { mountTabs } from "./tabs.js";
import { mountTrajectory } from "./trajectory.js";
import { isInProgressInteraction, partitionHistoryTurns } from "./turn-status.js";
import { initialSelection, requestFields, storedConnection } from "./selection/selection-model.js";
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
  chat.isAlive = () => !disposed && main.isConnected;
  chat.sessionEvents = createSessionEventsStore();

  const selectionData = Promise.allSettled([api.componentsCatalog(), api.tags()]);
  // カタログの取得中も既存の会話とサイドバーを表示する。
  chat.catalog = {
    aliases: Object.keys(config?.aliases ?? {}).sort().map((name) => ({ name })),
  };
  chat.initialSelection = (settings, turns) => initialSelection({
    catalog: chat.catalog, sessionSettings: settings, turns, preferred: preferredModel(),
    rememberedConnection: (ref) => chat.modelConnections?.get(ref) ?? null,
  });
  chat.selection = chat.initialSelection();
  chat.loadingSelection = true;
  chat.requestModel = () => requestFields(chat.selection).model;

  const sidebar = mountSidebar(chat);
  mountComposer(chat);
  mountConversation(chat);
  chat.registerMoveToProject(sidebar.moveSession);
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
      el("div", { class: "chat-header-left" }, sidebar.drawerToggle, chat.titleWrap, chat.settingsMeta),
      el("div", { class: "chat-header-right" }, chat.execLink, chat.headerMenu)),
    tabs.tablist,
    chat.handoffBanner,
    chat.errorArea,
    tabs.panelsWrap,
    chat.composerForm,
    statusBar.node);

  main.replaceChildren(el("div", { class: "chat-layout" }, sidebar.backdrop, sidebar.node, stage));
  turnStore.setOpenConversation(chat.conversationKey);
  tabs.restore(chat.conversationKey);
  chat.syncSelectionRow();
  chat.updateHeader();
  chat.syncSendButton();
  chat.refreshInsights();

  sidebar.restore();
  const sessionsPromise = chat.loadSessions();
  const activeTurnsPromise = turnStore.syncActiveTurns();
  const catalogReady = selectionData.then(([catalogResult, tagsResult]) => {
    if (!chat.isAlive()) return;
    if (catalogResult.status === "fulfilled") chat.catalog = catalogResult.value;
    else chat.errorArea.append(errorLine(`Could not load selection catalog: ${catalogResult.reason.message}`));
    chat.tags = tagsResult.status === "fulfilled" ? tagsResult.value : null;
    if (initialRoute.conversationKey) return;
    chat.selection = chat.initialSelection();
    chat.loadingSelection = false;
    chat.syncSelectionRow();
    chat.renderAttachments();
    chat.syncSendButton();
  });
  const tasks = [
    catalogReady,
    sessionsPromise,
    catalogReady.then(() => sidebar.loadProjects()),
    activeTurnsPromise,
  ];
  if (chat.conversationKey) {
    chat.messagesEl.replaceChildren(loadingState("Loading conversation…"));
    tasks.push((async () => {
      try {
        const [detail] = await Promise.all([
          api.sessionDetail(chat.conversationKey, {
            provider: chat.sourceProvider, runtimeSessionId: chat.sourceRuntimeSessionId,
          }),
          catalogReady,
        ]);
        if (!chat.isAlive()) return;
        const rawTurns = (detail && detail.turns) || [];
        chat.handoff = detail?.handoff;
        chat.rewindContext = detail?.rewind_context ?? [];
        if (!chat.handoff && rawTurns.length) {
          const first = rawTurns[0];
          const legacy = legacyHandoff(first.prompt, first.model);
          if (legacy) {
            chat.handoff = legacy.record;
            rawTurns[0] = { ...first, prompt: legacy.prompt };
          }
        }
        chat.showDelegatedFrom(rawTurns.map((turn) => turn.metadata?.parent_conversation_key)
          .find((key) => typeof key === "string" && key));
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
        chat.sessionLastModel = [...rawTurns].reverse().find((t) => t.model)?.model
          || liveRecord?.model
          || null;
        const settings = detail?.settings;
        chat.sessionConnection = storedConnection(settings);
        const liveAlias = liveRecord?.model;
        chat.selection = chat.initialSelection(
          liveAlias && !settings?.alias && !settings?.model && chat.catalog.aliases?.some(({ name }) => name === liveAlias)
            ? { ...settings, alias: liveAlias } : settings,
          rawTurns,
        );
        chat.resetSettingsBaseline();
        chat.loadingSelection = false;
        chat.syncSelectionRow();
        chat.renderAttachments();
        chat.updateHeader();
        chat.renderTurns();
        chat.bindLiveTurn(chat.conversationKey);
        chat.refreshInsights();
        void chat.sessionEvents.ensureAllEvents();
        await chat.syncHandoffBanner();
        chat.renderSessionList();
        chat.syncSendButton();
      } catch (err) {
        await catalogReady;
        if (chat.isAlive()) {
          chat.selection = chat.initialSelection();
          chat.loadingSelection = false;
          chat.syncSelectionRow();
          chat.renderAttachments();
          chat.syncSendButton();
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
    chat.closeSelectionPopup?.();
    chat.streamCleanup?.();
    turnStore.setOpenConversation(null);
    disposed = true;
  };
}
