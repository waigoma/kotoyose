// Executions: the conversation list (search, subagent filter, paging).

import { api } from "../../core/api.js";
import { delegatedChip, dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { listFilter, rowMeta } from "../../components/list.js";
import { emptyState, errorState } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { count, timeLabel } from "../../core/format.js";
import { isSelectedSession, sessionHref } from "./routes.js";

export const SESSION_LIMIT = 100;
const SEARCH_DEBOUNCE_MS = 200;

// Remembered across visits to the page.
let searchQuery = "";
let showSubagents = true;

/** First page of conversations for the current search / filter. */
export function fetchSessionsPage(offset = 0) {
  return api.sessions(SESSION_LIMIT, offset, { includeSubagents: showSubagents, q: searchQuery });
}

export const pageItems = (res) => (res && (res.events || res.items)) || [];

/** Keeps a long conversation key readable in the row; the full key stays in the tooltip. */
function shortKey(key) {
  return key.length > 18 ? `${key.slice(0, 13)}…` : key;
}

function delegationTitle(delegation) {
  if (!delegation) return undefined;
  return [
    delegation.parent_conversation_key ? `Parent: ${delegation.parent_conversation_key}` : null,
    delegation.parent_turn_id ? `Parent turn: ${delegation.parent_turn_id}` : null,
  ].filter(Boolean).join("\n") || undefined;
}

function sessionRow(session, selected) {
  const metaParts = [
    session.title ? el("span", { class: "mono" }, session.conversation_key) : null,
    session.model,
    session.last_seen_at ? el("span", { class: "mono" }, timeLabel(session.last_seen_at)) : null,
  ];
  if (session.provider) metaParts.push(session.provider);
  if (session.source_machine) metaParts.push(session.source_machine);
  if (session.origin_hint) metaParts.push(session.origin_hint);
  const delegation = session.delegation;
  const parentTitle = delegationTitle(delegation);
  if (delegation?.parent_conversation_key) {
    metaParts.push(el("span", { class: "mono", title: parentTitle },
      `from ${shortKey(delegation.parent_conversation_key)}`));
  }
  return el("a", {
    class: "row route-row",
    href: sessionHref(session),
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("div", { class: "row-title-line" },
      el("span", { class: session.title ? "row-title" : "row-title mono" }, session.title || session.conversation_key || "—"),
      delegation ? delegatedChip(parentTitle) : null),
    rowMeta(metaParts)),
  el("span", { class: "row-sub" },
    session.is_active ? dot("positive") : null,
    `${count(session.turn_count)} ${session.turn_count === 1 ? "turn" : "turns"}`));
}

/** Search box and subagent toggle; both reload the first page. */
function listControls({ fetchSessions, isAlive }) {
  return listFilter({
    query: searchQuery,
    label: "Search conversations",
    placeholder: "Search all conversations by title, key, model, machine, session…",
    debounceMs: SEARCH_DEBOUNCE_MS,
    onSearch: (query) => {
      searchQuery = query;
      if (isAlive()) fetchSessions({ append: false });
    },
    toggle: {
      label: "Show delegated",
      checked: showSubagents,
      onChange: async (checked) => {
        showSubagents = checked;
        await fetchSessions({ append: false });
      },
    },
  });
}

/**
 * The "Conversations" card. `updateTitle` refreshes a row in place after a rename.
 * @returns {HTMLElement & { updateTitle: (key: string, title: string|null, customTitle: string|null) => void }}
 */
export function sessionsCard({ sessions, total: initialTotal, error, target, isAlive }) {
  const rowsWrap = el("div", { class: "rows" });
  const footerWrap = el("div", { class: "card-body" });
  let total = typeof initialTotal === "number" ? initialTotal : sessions.length;
  let sessionsError = error;
  let fetchSeq = 0;
  let loadingMore = false;

  function renderList() {
    const needle = searchQuery.trim();
    node.setCount(sessions.length < total ? `${count(sessions.length)} / ${count(total)}` : count(total));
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
      const res = await fetchSessionsPage(offset);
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

  const node = card({
    title: "Conversations",
    flush: true,
    body: [listControls({ fetchSessions, isAlive }), rowsWrap, footerWrap],
    ariaLabel: "Conversations",
  });
  renderList();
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
