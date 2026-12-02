import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { el, preservingFocus } from "../../core/dom.js";
import { emptyState } from "../../components/states.js";
import { count, timeLabel } from "../../core/format.js";
import { chatHash, enc } from "./helpers.js";
import { mergeProvisionalSessions } from "./session-events.js";
import { normalizeSessionLiveStatus } from "./turn-status.js";
import { turnStore, TURN_STATUS, TURN_STATUS_META } from "./turn-store.js";

const SESSION_LIMIT = 50;
const SEARCH_DEBOUNCE_MS = 200;
let sidebarQuery = "";
let cachedSessions = [];
let cachedSessionsTotal = 0;
let cachedSidebarQuery = "";
let cachedSidebarScrollTop = 0;
function chatHref(session) {
  const key = session.conversation_key || "";
  if (!session.provider && !session.runtime_session_id) return chatHash(key);
  return `${chatHash(key)}/${enc(session.provider || "~")}/${enc(session.runtime_session_id || "~")}`;
}

export function mountSidebar(chat) {
  let loadingMore = false;
  let sessionsTotal = 0;
  let sessions = [];
  let sidebarFetchSeq = 0;
  let searchTimer = null;
  // ── Left sidebar: sessions list ───────────────────────────────────────
  const newChatBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "+ New chat");
  const searchInput = el("input", {
    class: "input",
    type: "search",
    value: sidebarQuery,
    placeholder: "Search chats…",
    "aria-label": "Search chats",
  });
  const listWrap = el("div", { class: "chat-sidebar-list" });
  const listFooter = el("div", { class: "chat-sidebar-foot", hidden: true });

  listWrap.addEventListener("scroll", () => { cachedSidebarScrollTop = listWrap.scrollTop; });

  chat.renderSessionList = function() {
    const scrollTop = listWrap.scrollTop;
    listFooter.replaceChildren();
    listFooter.hidden = true;
    const displaySessions = mergeProvisionalSessions(sessions, turnStore.provisionalSessions(), sidebarQuery);
    if (!displaySessions.length) {
      listWrap.replaceChildren(emptyState(
        sidebarQuery.trim() ? `No matches for "${sidebarQuery.trim()}".` : "No conversations yet."));
      return;
    }
    const statuses = turnStore.statuses();
    preservingFocus(listWrap, () => {
      listWrap.replaceChildren(...displaySessions.map((item) => {
        const selected = Boolean(chat.conversationKey && item.conversation_key === chat.conversationKey
          && (!chat.sourceRuntimeSessionId || item.runtime_session_id === chat.sourceRuntimeSessionId));
        const hasStoreRecord = Boolean(item.conversation_key && turnStore.get(item.conversation_key));
        const rawStatus = hasStoreRecord
          ? (statuses.get(item.conversation_key) || null)
          : (statuses.get(item.conversation_key) || item.live_status || (item.is_active ? TURN_STATUS.RUNNING : null));
        const liveStatus = normalizeSessionLiveStatus(rawStatus, item);
        const statusMeta = liveStatus ? TURN_STATUS_META[liveStatus] : null;
        const showStatus = Boolean(statusMeta?.badge);
        const statusDot = showStatus ? dot(statusMeta.tone) : null;
        if (statusDot) statusDot.setAttribute("title", statusMeta.label);
        const statusCue = showStatus && statusMeta.badgeLabel
          ? el("span", { class: `chat-session-status is-${statusMeta.tone}`, "aria-hidden": "true" }, statusMeta.badgeLabel)
          : null;
        const srStatus = showStatus
          ? el("span", { class: "sr-only" }, ` (${statusMeta.label})`)
          : null;
        const link = el("a", {
          class: "chat-session-item",
          href: chatHref(item),
          "aria-current": selected ? "true" : null,
        },
        el("div", { class: "chat-session-head" },
          statusDot,
          el("span", { class: item.title ? "chat-session-title" : "chat-session-title mono" },
            item.title || item.conversation_key || "—"),
          statusCue,
          srStatus),
        el("div", { class: "chat-session-meta small muted" },
          item.model || "—",
          item.last_seen_at ? ` · ${timeLabel(item.last_seen_at)}` : ""));
        link.addEventListener("click", () => { cachedSidebarScrollTop = listWrap.scrollTop; });
        return link;
      }));
    });
    if (sessions.length < sessionsTotal) {
      const btn = el("button", { type: "button", class: "btn btn-sm", disabled: loadingMore },
        loadingMore ? "Loading…" : `Load more (${count(sessionsTotal - sessions.length)})`);
      btn.addEventListener("click", () => chat.loadSessions({ append: true }));
      listFooter.append(btn);
      listFooter.hidden = false;
    }
    listWrap.scrollTop = scrollTop;
  };

  chat.loadSessions = async function({ append = false } = {}) {
    const seq = ++sidebarFetchSeq;
    const isUnfilteredReload = !append && !sidebarQuery.trim();
    const reloadSnapshot = isUnfilteredReload
      ? turnStore.captureReloadSnapshot()
      : null;
    if (append) {
      loadingMore = true;
      chat.renderSessionList();
    }
    try {
      const res = await api.sessions(append ? SESSION_LIMIT : Math.max(SESSION_LIMIT, cachedSessions.length), append ? sessions.length : 0, { q: sidebarQuery });
      if (!chat.isAlive() || seq !== sidebarFetchSeq) return null;
      const items = (res && res.items) || [];
      sessions = append ? [...sessions, ...items] : items;
      sessionsTotal = typeof res?.total === "number" ? res.total : sessions.length;
      cachedSessions = sessions;
      cachedSessionsTotal = sessionsTotal;
      cachedSidebarQuery = sidebarQuery;
      if (reloadSnapshot) {
        turnStore.clearCompletedProvisionals(items, reloadSnapshot);
      }
      return isUnfilteredReload
        ? new Set(items.map((item) => item?.conversation_key).filter(Boolean))
        : null;
    } catch {
      // Keep existing list on transient error.
      return null;
    } finally {
      if (chat.isAlive() && seq === sidebarFetchSeq) {
        loadingMore = false;
        chat.renderSessionList();
      }
    }
  };

  searchInput.addEventListener("input", () => {
    sidebarQuery = searchInput.value;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => chat.loadSessions({ append: false }), SEARCH_DEBOUNCE_MS);
  });

  newChatBtn.addEventListener("click", () => {
    const baseHash = chatHash();
    if (location.hash === baseHash) {
      chat.resetToNewChat();
    } else {
      location.hash = baseHash;
    }
  });

  const unsubscribeStatuses = turnStore.onStatusChange(() => {
    if (chat.isAlive()) chat.renderSessionList();
  });

  const sidebar = el("aside", { class: "card chat-sidebar", "aria-label": "Conversations" },
    el("div", { class: "card-head chat-sidebar-head" },
      el("h2", { class: "card-title" }, "Chats"),
      newChatBtn),
    el("div", { class: "chat-sidebar-search" }, searchInput),
    listWrap,
    listFooter);

  function restore() {
    if (cachedSessions.length && cachedSidebarQuery === sidebarQuery) {
      sessions = cachedSessions;
      sessionsTotal = cachedSessionsTotal;
      const scrollTop = cachedSidebarScrollTop;
      chat.renderSessionList();
      listWrap.scrollTop = scrollTop;
      if (typeof globalThis.requestAnimationFrame === "function") {
        globalThis.requestAnimationFrame(() => {
          if (chat.isAlive()) listWrap.scrollTop = cachedSidebarScrollTop;
        });
      }
    }

  }
  function cleanup() {
    cachedSidebarScrollTop = listWrap.scrollTop;
    if (searchTimer) clearTimeout(searchTimer);
    unsubscribeStatuses();
  }
  return { node: sidebar, restore, cleanup };
}
