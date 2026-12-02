import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine, loadingState } from "../../components/states.js";
import { computeSessionMetrics } from "./chat-metrics.js";
import { mountContextPanel } from "./context-panel.js";
import { parseRoute, pickInitialModel } from "./helpers.js";
import { mountSidebar } from "./sidebar.js";
import { mountComposer } from "./composer.js";
import { mountConversation } from "./conversation.js";
import { mountStatusBar } from "./status-bar.js";
import { mountStream } from "./stream.js";
import { mountTabs } from "./tabs.js";
import { mountTrajectory } from "./trajectory.js";
import { turnStore } from "./turn-store.js";

export async function renderChat(main, { config, rest }) {
  const chat = { main, config, rest };
  main.classList.add("main--wide", "main--chat");
  const initialRoute = parseRoute(rest);

  let disposed = false;

  chat.conversationKey = initialRoute.conversationKey;
  chat.sourceProvider = initialRoute.provider;
  chat.sourceRuntimeSessionId = initialRoute.runtimeSessionId;
  chat.sessionTitle = null;
  chat.sessionCustomTitle = null;
  chat.turns = [];
  chat.turnEvents = new Map();
  chat.turnEventsInflight = new Set();
  chat.sessionLastModel = null;
  chat.attachments = [];
  chat.cwdValue = "";
  chat.effortValue = "";

  chat.isAlive = () => !disposed && main.isConnected;

  const sidebar = mountSidebar(chat);
  mountComposer(chat);
  mountConversation(chat);
  mountStream(chat);

  const trajectory = mountTrajectory();
  const contextPanel = mountContextPanel();
  const statusBar = mountStatusBar();

  chat.getSessionTurns = () => {
    const list = chat.turns.slice();
    const live = chat.conversationKey ? turnStore.get(chat.conversationKey) : null;
    if (live) {
      const alreadyListed = list.some((t) => (
        t._turnRecord === live
        || (live.interactionId != null && t.id === live.interactionId)
      ));
      if (!alreadyListed) {
        list.push({
          _turnRecord: live,
          id: live.interactionId ?? null,
          model: live.model || null,
        });
      }
    }
    return list;
  };

  let tabs;
  chat.refreshInsights = () => {
    if (!chat.isAlive() && main.children.length === 0) return;
    const metrics = computeSessionMetrics(chat.getSessionTurns(), chat.turnEvents);
    statusBar.update(metrics);
    if (tabs?.activeTab() === "trajectory") trajectory.update(metrics.turnSummaries);
    if (tabs?.activeTab() === "context") contextPanel.update(metrics);
  };

  chat.ensureTurnEvents = async () => {
    if (typeof api.interactionEvents !== "function") return;
    const pending = [];
    for (const turn of chat.turns) {
      if (turn.id == null || turn._turnRecord || Array.isArray(turn.events)) continue;
      if (chat.turnEvents.has(turn.id) || chat.turnEventsInflight.has(turn.id)) continue;
      chat.turnEventsInflight.add(turn.id);
      pending.push(
        api.interactionEvents(turn.id)
          .then((res) => {
            const items = (res && (res.items || res.events)) || [];
            chat.turnEvents.set(turn.id, items);
          })
          .catch(() => {})
          .finally(() => {
            chat.turnEventsInflight.delete(turn.id);
          }),
      );
    }
    if (!pending.length) return;
    await Promise.allSettled(pending);
    if (chat.isAlive()) chat.refreshInsights();
  };

  tabs = mountTabs(chat, {
    panels: {
      chat: chat.messagesEl,
      trajectory: trajectory.node,
      context: contextPanel.node,
    },
    onChange(tabId) {
      chat.refreshInsights();
      if (tabId === "trajectory" || tabId === "context") {
        void chat.ensureTurnEvents();
      }
    },
  });

  chat.resetPanels = () => {
    chat.turnEvents.clear();
    chat.turnEventsInflight.clear();
    trajectory.reset();
    tabs.reset();
    chat.refreshInsights();
  };

  // Assemble workspace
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
  // Initial load: sessions list + live turns + current conversation if specified in URL
  const tasks = [chat.loadSessions(), turnStore.syncActiveTurns()];
  if (chat.conversationKey) {
    chat.messagesEl.replaceChildren(loadingState("Loading conversation…"));
    tasks.push((async () => {
      try {
        const detail = await api.sessionDetail(chat.conversationKey, {
          provider: chat.sourceProvider,
          runtimeSessionId: chat.sourceRuntimeSessionId,
        });
        if (!chat.isAlive()) return;
        chat.turns = (detail && detail.turns) || [];
        chat.sessionTitle = detail?.title || null;
        chat.sessionCustomTitle = detail?.custom_title || null;
        chat.cwdValue = detail?.settings?.cwd || "";
        chat.effortValue = detail?.settings?.reasoning_effort || "";
        chat.sessionLastModel = [...chat.turns].reverse().find((t) => t.model)?.model || null;
        const picked = pickInitialModel(config, chat.turns);
        if (picked) chat.modelSelect.value = picked;
        chat.syncCwdControls();
        chat.syncEffortControl();
        chat.updateHeader();
        chat.renderTurns();
        chat.bindLiveTurn(chat.conversationKey);
        chat.refreshInsights();
        void chat.ensureTurnEvents();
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
    sidebar.cleanup();
    chat.composerCleanup?.();
    chat.streamCleanup?.();
    turnStore.setOpenConversation(null);
    disposed = true;
  };
}
