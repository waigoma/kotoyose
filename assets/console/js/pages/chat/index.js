import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine, loadingState } from "../../components/states.js";
import { parseRoute, pickInitialModel } from "./helpers.js";
import { mountSidebar } from "./sidebar.js";
import { mountComposer } from "./composer.js";
import { mountConversation } from "./conversation.js";
import { mountStream } from "./stream.js";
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
  chat.sessionLastModel = null;
  chat.attachments = [];
  chat.cwdValue = "";
  chat.effortValue = "";

  chat.isAlive = () => !disposed && main.isConnected;

  const sidebar = mountSidebar(chat);
  mountComposer(chat);
  mountConversation(chat);
  mountStream(chat);
  // Assemble workspace
  const stage = el("section", { class: "card chat-stage", "aria-label": "Active conversation" },
    el("header", { class: "card-head chat-header" },
      el("div", { class: "chat-header-left" }, chat.titleWrap, chat.settingsMeta, chat.renameBtn),
      el("div", { class: "chat-header-right" }, chat.execLink, chat.deleteSlot)),
    chat.handoffBanner,
    chat.errorArea,
    chat.messagesEl,
    chat.composerForm);

  main.replaceChildren(el("div", { class: "chat-layout" }, sidebar.node, stage));
  turnStore.setOpenConversation(chat.conversationKey);
  chat.syncCwdControls();
  chat.syncEffortControl();
  chat.updateHeader();
  chat.syncSendButton();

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
        await chat.syncHandoffBanner();
        chat.renderSessionList();
        chat.syncSendButton();
      } catch (err) {
        if (chat.isAlive()) {
          chat.messagesEl.replaceChildren(errorLine(`Could not load conversation: ${err.message}`));
          chat.bindLiveTurn(chat.conversationKey);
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
