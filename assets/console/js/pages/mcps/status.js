// Connection state of the configured MCP servers on the list page: a cached overview plus on-demand checks.
// One module-level store lives across page renders (a save re-renders the page), and every status control is a
// "slot" that redraws itself whenever the store changes.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";

const STATES = {
  connected: { tone: "positive", label: "Connected" },
  auth_error: { tone: "negative", label: "Auth error" },
  unreachable: { tone: "negative", label: "Unreachable" },
  error: { tone: "warning", label: "Error" },
};
const NOT_CHECKED = { tone: "", label: "Not checked" };
const ROW_ERROR_LIMIT = 80;

const store = {
  supported: null, // null until the first load; false when the backend has no status endpoint
  checkedAt: null,
  items: {},
  busy: new Set(),
  allBusy: false,
  failure: null,
  names: [],
  slots: [],
};

/** Forget everything (tests, and a fresh page render drops its old slots with `beginPage`). */
export function resetMcpStatusStore() {
  Object.assign(store, { supported: null, checkedAt: null, items: {}, allBusy: false, failure: null, names: [], slots: [] });
  store.busy = new Set();
}

/** Start a page render: the server names it lists, and no slots yet. */
export function beginPage(names) {
  store.names = names;
  store.slots = [];
}

const isBusy = (name) => store.allBusy || store.busy.has(name);
const anyBusy = () => store.allBusy || store.busy.size > 0;

function notify() {
  for (const slot of store.slots) draw(slot);
}

function draw(slot) {
  if (store.supported === false || store.supported === null) {
    slot.container.replaceChildren();
    return;
  }
  const node = slot.build();
  slot.container.replaceChildren(...(node ? [node] : []));
}

function slot(build) {
  const container = el("span", { class: "mcp-slot" });
  const entry = { container, build };
  store.slots.push(entry);
  draw(entry);
  return container;
}

function newest(items, fallback) {
  const times = Object.values(items).map((item) => item?.checked_at).filter(Boolean).sort();
  return times.at(-1) || fallback || null;
}

function apply(data, { replace }) {
  const items = data?.items && typeof data.items === "object" ? data.items : {};
  store.items = replace ? { ...items } : { ...store.items, ...items };
  store.checkedAt = newest(store.items, data?.checked_at);
}

/** Fetch the cached status. A 404 (older backend) hides the status UI; other failures leave every server unchecked. */
export async function loadStatus() {
  try {
    apply(await api.mcpStatus(), { replace: true });
    store.supported = true;
  } catch (error) {
    if (error?.status === 404) {
      store.supported = false;
    } else {
      store.supported = true;
      store.items = {};
      store.checkedAt = null;
    }
  }
  notify();
}

/** Re-check `names` (all servers when null) and merge the answer. Resolves when the checks are done. */
export async function refreshStatus(names = null) {
  if (store.supported !== true) return;
  store.failure = null;
  if (names) for (const name of names) store.busy.add(name); else store.allBusy = true;
  notify();
  try {
    apply(await api.refreshMcpStatus(names), { replace: !names });
  } catch (error) {
    if (error?.status === 404) store.supported = false;
    else store.failure = error?.message || "Check failed.";
  } finally {
    if (names) for (const name of names) store.busy.delete(name); else store.allBusy = false;
    notify();
  }
}

const short = (text) => (text.length > ROW_ERROR_LIMIT ? `${text.slice(0, ROW_ERROR_LIMIT - 1)}…` : text);

/** The chip for one server's state. `busy` shows a checking placeholder. */
export function stateChip(entry, busy = false) {
  if (busy) {
    const chip = statusChip({ tone: "ring-positive", label: "Checking…" });
    chip.setAttribute("aria-busy", "true");
    return chip;
  }
  const state = STATES[entry?.state] || NOT_CHECKED;
  const tools = entry?.state === "connected" && Number.isFinite(entry.tool_count)
    ? `${entry.tool_count} ${entry.tool_count === 1 ? "tool" : "tools"}` : null;
  const chip = statusChip({ ...state, detail: tools });
  const title = entry?.error || tools || (entry?.checked_at ? null : "Not checked yet");
  if (title) chip.setAttribute("title", title);
  return chip;
}

/** Relative age of an ISO time: "just now", "5 min ago", "3 h ago", "2 d ago". */
export function relativeTime(iso, now = Date.now()) {
  const then = new Date(iso).getTime();
  if (Number.isNaN(then)) return String(iso);
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 45) return "just now";
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))} min ago`;
  if (seconds < 86400) return `${Math.round(seconds / 3600)} h ago`;
  return `${Math.round(seconds / 86400)} d ago`;
}

/** The state chip of one server, kept current. */
export function chipSlot(name) {
  return slot(() => stateChip(store.items[name], isBusy(name)));
}

/** The error text under a row title when the server is not connected. */
export function errorSlot(name) {
  return slot(() => {
    const entry = store.items[name];
    if (isBusy(name) || !entry?.error || entry.state === "connected") return null;
    return el("span", { class: "mcp-row-error small", title: entry.error }, short(entry.error));
  });
}

/** A small button that re-checks one server without opening its panel. */
export function rowRefreshSlot(name) {
  return slot(() => {
    const button = el("button", {
      class: "btn btn-sm btn-icon", type: "button", disabled: isBusy(name) || null,
      "aria-label": `Check ${name} again`, title: "Check again",
    }, "↻");
    button.addEventListener("click", (event) => {
      event.preventDefault?.();
      event.stopPropagation?.();
      return refreshStatus([name]);
    });
    return button;
  });
}

/** The "Check all" page action. */
export function checkAllSlot() {
  return slot(() => {
    const button = el("button", { class: "btn", type: "button", disabled: anyBusy() || store.names.length === 0 || null },
      store.allBusy ? "Checking…" : "Check all");
    button.addEventListener("click", () => refreshStatus(null));
    return button;
  });
}

/** "Last checked 5 min ago" for the list card. */
export function lastCheckedSlot() {
  return slot(() => {
    if (store.failure) return el("span", { class: "small error", role: "alert" }, store.failure);
    return el("span", { class: "small muted mcp-last-checked" },
      store.checkedAt ? `Last checked ${relativeTime(store.checkedAt)}` : "Not checked yet");
  });
}
