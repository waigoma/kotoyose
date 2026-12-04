// Accessible Chat / Trajectory / Context tabs with per-conversation sessionStorage persistence.

import { el } from "../../core/dom.js";

export const CHAT_TABS = Object.freeze([
  Object.freeze({ id: "chat", label: "Chat" }),
  Object.freeze({ id: "trajectory", label: "Trajectory" }),
  Object.freeze({ id: "context", label: "Context" }),
]);

export const DEFAULT_CHAT_TAB = "chat";
const TAB_STORAGE_PREFIX = "kotoyose.chat.tab:";

function isValidTab(tabId) {
  return CHAT_TABS.some((tab) => tab.id === tabId);
}

/** Tiny persistence adapter so store/metrics modules never touch sessionStorage or DOM. */
export function createTabStorage(storage = null) {
  const resolveStorage = () => storage || globalThis.sessionStorage || null;
  return {
    load(conversationKey) {
      if (!conversationKey) return DEFAULT_CHAT_TAB;
      try {
        const stored = resolveStorage()?.getItem(`${TAB_STORAGE_PREFIX}${conversationKey}`);
        return isValidTab(stored) ? stored : DEFAULT_CHAT_TAB;
      } catch {
        return DEFAULT_CHAT_TAB;
      }
    },
    save(conversationKey, tabId) {
      if (!conversationKey || !isValidTab(tabId)) return;
      try {
        resolveStorage()?.setItem(`${TAB_STORAGE_PREFIX}${conversationKey}`, tabId);
      } catch {
        // Ignore storage errors (private mode / quota).
      }
    },
  };
}

const KEY_OFFSET = Object.freeze({
  ArrowRight: 1,
  ArrowLeft: -1,
});

/**
 * Mount the accessible tablist and tabpanels for the Chat workspace.
 * `panels` maps tab ids ("chat", "trajectory", "context") to their child content nodes.
 */
export function mountTabs(chat, { panels, storage = createTabStorage(), onChange = null }) {
  let currentTab = DEFAULT_CHAT_TAB;
  const tabButtons = new Map();
  const panelNodes = new Map();

  function applySelection(tabId) {
    currentTab = isValidTab(tabId) ? tabId : DEFAULT_CHAT_TAB;
    for (const tab of CHAT_TABS) {
      const selected = tab.id === currentTab;
      const btn = tabButtons.get(tab.id);
      const panel = panelNodes.get(tab.id);
      if (btn) {
        btn.setAttribute("aria-selected", String(selected));
        btn.setAttribute("tabindex", selected ? "0" : "-1");
        btn.className = selected ? "chat-tab is-active" : "chat-tab";
      }
      if (panel) {
        panel.hidden = !selected;
      }
    }
  }

  function selectTab(tabId) {
    const next = isValidTab(tabId) ? tabId : DEFAULT_CHAT_TAB;
    applySelection(next);
    if (chat.conversationKey) storage.save(chat.conversationKey, next);
    onChange?.(next);
  }

  function moveByKey(currentIndex, key) {
    if (key === "Home") return 0;
    if (key === "End") return CHAT_TABS.length - 1;
    const offset = KEY_OFFSET[key];
    if (offset === undefined) return null;
    return (currentIndex + offset + CHAT_TABS.length) % CHAT_TABS.length;
  }

  const tablist = el("div", {
    class: "chat-tabs",
    role: "tablist",
    "aria-label": "Conversation views",
  });

  const panelsWrap = el("div", { class: "chat-panels" });

  CHAT_TABS.forEach((tab, index) => {
    const tabDomId = `chat-tab-${tab.id}`;
    const panelDomId = `chat-panel-${tab.id}`;
    const btn = el("button", {
      type: "button",
      role: "tab",
      id: tabDomId,
      class: "chat-tab",
      "aria-selected": "false",
      "aria-controls": panelDomId,
      tabindex: "-1",
    }, tab.label);

    btn.addEventListener("click", () => selectTab(tab.id));
    btn.addEventListener("keydown", (event) => {
      const targetIndex = moveByKey(index, event.key);
      if (targetIndex === null) return;
      event.preventDefault?.();
      const targetTab = CHAT_TABS[targetIndex];
      selectTab(targetTab.id);
      tabButtons.get(targetTab.id)?.focus();
    });

    const panel = el("div", {
      role: "tabpanel",
      id: panelDomId,
      class: `chat-tabpanel chat-tabpanel--${tab.id}`,
      "aria-labelledby": tabDomId,
      hidden: true,
    }, panels[tab.id]);

    tabButtons.set(tab.id, btn);
    panelNodes.set(tab.id, panel);
    tablist.append(btn);
    panelsWrap.append(panel);
  });

  applySelection(DEFAULT_CHAT_TAB);

  return {
    tablist,
    panelsWrap,
    activeTab: () => currentTab,
    select: selectTab,
    restore(conversationKey) {
      applySelection(storage.load(conversationKey));
    },
    reset() {
      applySelection(DEFAULT_CHAT_TAB);
    },
  };
}
