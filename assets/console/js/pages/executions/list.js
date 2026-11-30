// Executions: the conversation list (search, subagent filter, paging).

import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { rowMeta } from "../../components/list.js";
import { emptyState, errorState } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { count, timeLabel } from "../../core/format.js";
import { isSelectedSession, sessionHref } from "./routes.js";

export const SESSION_LIMIT = 100;
const SEARCH_DEBOUNCE_MS = 200;

// Remembered across visits to the page.
let searchQuery = "";
let showSubagents = false;

/** First page of conversations for the current search / filter. */
export function fetchSessionsPage() {
  return api.sessions(SESSION_LIMIT, 0, { includeSubagents: showSubagents, q: searchQuery });
}

export const pageItems = (res) => (res && (res.events || res.items)) || [];

function sessionRow(session, selected) {
  const metaParts = [
    session.title ? el("span", { class: "mono" }, session.conversation_key) : null,
    session.model,
    session.last_seen_at ? el("span", { class: "mono" }, timeLabel(session.last_seen_at)) : null,
  ];
  if (session.provider) metaParts.push(session.provider);
  if (session.source_machine) metaParts.push(session.source_machine);
  if (session.origin_hint) metaParts.push(session.origin_hint);
  return el("a", {
    class: "row route-row",
    href: sessionHref(session),
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("span", { class: session.title ? "row-title" : "row-title mono" }, session.title || session.conversation_key || "—"),
    rowMeta(metaParts)),
  el("span", { class: "row-sub" },
    session.is_active ? dot("positive") : null,
    `${count(session.turn_count)} ${session.turn_count === 1 ? "turn" : "turns"}`));
}

/** Search box, subagent toggle, and the "Load more" footer; each part is wired to `fetchSessions`. */
function listControls({ fetchSessions, registerTimer, isAlive }) {
  const searchInput = el("input", {
    class: "input",
    type: "search",
    value: searchQuery,
    placeholder: "Search all conversations by title, key, model, machine, session…",
    "aria-label": "Search conversations",
  });
  let searchTimer = null;
  searchInput.addEventListener("input", () => {
    searchQuery = searchInput.value;
    if (searchTimer !== null) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      fetchSessions({ append: false });
    }, SEARCH_DEBOUNCE_MS);
    registerTimer(searchTimer);
  });
  searchInput.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    if (searchTimer !== null) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
    fetchSessions({ append: false });
  });
  const subagentToggle = el("input", { type: "checkbox", checked: showSubagents });
  subagentToggle.addEventListener("change", async () => {
    showSubagents = subagentToggle.checked;
    subagentToggle.disabled = true;
    await fetchSessions({ append: false });
    if (isAlive()) subagentToggle.disabled = false;
  });
  return el("div", { class: "list-filter" },
    searchInput,
    el("label", { class: "small" }, subagentToggle, " Show subagent / delegated"));
}

/**
 * The "Conversations" card. `updateTitle` refreshes a row in place after a rename.
 * @returns {HTMLElement & { updateTitle: (key: string, title: string|null, customTitle: string|null) => void }}
 */
export function sessionsCard({ sessions, total: initialTotal, error, target, isAlive, registerTimer }) {
  const countNode = el("span", { class: "mono small muted" });
  const rowsWrap = el("div", { class: "rows" });
  const footerWrap = el("div", { class: "card-body" });
  let total = typeof initialTotal === "number" ? initialTotal : sessions.length;
  let sessionsError = error;
  let fetchSeq = 0;
  let loadingMore = false;

  function renderList() {
    const needle = searchQuery.trim();
    countNode.textContent = sessions.length < total ? `${count(sessions.length)} / ${count(total)}` : count(total);
    footerWrap.replaceChildren();
    footerWrap.hidden = true;
    if (sessionsError) {
      rowsWrap.replaceChildren(errorState(`Conversations are unavailable: ${sessionsError.message}`));
      return;
    }
    if (sessions.length === 0) {
      rowsWrap.replaceChildren(emptyState(needle
        ? `No conversations match "${needle}".`
        : "No conversations recorded yet."));
      return;
    }
    rowsWrap.replaceChildren(...sessions.map((s) => sessionRow(s, isSelectedSession(s, target))));
    if (sessions.length < total) {
      const loadMoreBtn = el("button", { type: "button", class: "btn btn-sm", disabled: loadingMore },
        loadingMore ? "Loading…" : `Load more (${count(total - sessions.length)} remaining)`);
      loadMoreBtn.addEventListener("click", () => fetchSessions({ append: true }));
      footerWrap.append(loadMoreBtn);
      footerWrap.hidden = false;
    }
  }

  async function fetchSessions({ append = false } = {}) {
    const seq = ++fetchSeq;
    const offset = append ? sessions.length : 0;
    if (append) {
      loadingMore = true;
      renderList();
    }
    try {
      const res = append
        ? await api.sessions(SESSION_LIMIT, offset, { includeSubagents: showSubagents, q: searchQuery })
        : await fetchSessionsPage();
      if (!isAlive() || seq !== fetchSeq) return;
      const items = pageItems(res);
      sessions = append ? [...sessions, ...items] : items;
      total = (res && typeof res.total === "number") ? res.total : sessions.length;
      sessionsError = null;
    } catch (err) {
      if (!isAlive() || seq !== fetchSeq) return;
      sessionsError = err;
    } finally {
      if (isAlive() && seq === fetchSeq) {
        loadingMore = false;
        renderList();
      }
    }
  }

  renderList();
  const node = card({
    title: "Conversations",
    count: null,
    actions: countNode,
    flush: true,
    body: [listControls({ fetchSessions, registerTimer, isAlive }), rowsWrap, footerWrap],
    ariaLabel: "Conversations",
  });
  node.updateTitle = (conversationKey, title, customTitle) => {
    sessions.forEach((session, index) => {
      if (session.conversation_key !== conversationKey) return;
      session.title = title;
      session.custom_title = customTitle;
      const row = rowsWrap.children[index];
      if (row) row.replaceChildren(...sessionRow(session, isSelectedSession(session, target)).children);
    });
  };
  return node;
}
