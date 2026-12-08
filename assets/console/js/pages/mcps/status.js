// Connection state of the configured MCP servers on the list page: a cached overview plus on-demand checks.
// One module-level store lives across page renders (a save re-renders the page), and every status control is a
// "slot" that redraws itself whenever the store changes.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { dot, statusChip } from "../../components/badge.js";

const STATES = {
  connected: { tone: "positive", label: "Connected" },
  auth_error: { tone: "negative", label: "Auth error" },
  unreachable: { tone: "negative", label: "Unreachable" },
  error: { tone: "warning", label: "Error" },
};
const NOT_CHECKED = { tone: "", label: "Not checked" };

/** The display state shared by the list, editor and alias preview. */
export function mcpState(entry) {
  return Object.hasOwn(STATES, entry?.state) ? STATES[entry.state] : NOT_CHECKED;
}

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
  autoTried.clear();
}

/** Start a page render: the server names it lists, and no slots yet. */
export function beginPage(names) {
  store.names = names;
  store.slots = [];
}

const isBusy = (name) => store.allBusy || store.busy.has(name);

/** Whether `name` is being checked right now (by Check all, the page's auto-check or its own ↻). */
export const isCheckingServer = (name) => store.supported === true && isBusy(name);

// When each server was last checked automatically, across page renders: a check that fails leaves the server
// stale, and without this every list click (which re-renders the page) would start it again.
const autoTried = new Map();
const anyBusy = () => store.allBusy || store.busy.size > 0;

function notify() {
  for (const slot of store.slots) draw(slot);
}

function draw(slot) {
  if (!slot.always && store.supported !== true) {
    slot.container.replaceChildren();
    return;
  }
  const node = slot.build();
  if (!node || !slot.container.contains(node)) slot.container.replaceChildren(...(node ? [node] : []));
}

function createSlot(build, always = false) {
  const container = el("span", { class: "mcp-slot" });
  const entry = { container, build, always };
  store.slots.push(entry);
  draw(entry);
  return { node: container, redraw: () => draw(entry) };
}

const slot = (build) => createSlot(build).node;

function newest(items, fallback) {
  const times = Object.values(items).map((item) => item?.checked_at).filter(Boolean).sort();
  return times.at(-1) || fallback || null;
}

function apply(data, { replace }) {
  const items = data?.items && typeof data.items === "object" ? data.items : {};
  store.items = replace ? { ...items } : { ...store.items, ...items };
  store.checkedAt = newest(store.items, data?.checked_at);
}

/** A cached result younger than this is shown as is; an older or missing one is checked again when the page opens. */
export const AUTO_CHECK_AFTER_MS = 5 * 60 * 1000;

/** The servers among `names` whose cached result is missing or older than `maxAgeMs` at time `now`. */
export function staleNames(names, items, now, maxAgeMs = AUTO_CHECK_AFTER_MS) {
  return names.filter((name) => {
    const at = Date.parse(items?.[name]?.checked_at ?? "");
    return !Number.isFinite(at) || now - at > maxAgeMs;
  });
}

/**
 * Fetch the cached status, then check again the servers whose result is missing or stale.
 * A 404 (older backend) hides the status UI; other failures leave every server unchecked and check nothing.
 */
export async function loadStatus() {
  let loaded = false;
  try {
    apply(await api.mcpStatus(), { replace: true });
    store.supported = true;
    store.failure = null;
    loaded = true;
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
  if (!loaded || store.allBusy) return;
  const now = Date.now();
  const stale = staleNames(store.names, store.items, now)
    .filter((name) => !isBusy(name) && !(now - (autoTried.get(name) ?? -Infinity) < AUTO_CHECK_AFTER_MS));
  for (const name of stale) autoTried.set(name, now);
  if (stale.length) void refreshStatus(stale);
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
    if (error?.status === 404 && !names) store.supported = false; // an older backend without the endpoint
    else if (error?.status === 404) {
      store.failure = names.length === 1 ? "This server is no longer configured; reload the page."
        : "A server is no longer configured; reload the page.";
    } else store.failure = error?.message || "Check failed.";
  } finally {
    if (names) for (const name of names) store.busy.delete(name); else store.allBusy = false;
    notify();
  }
}

/** Format a reported tool count, including zero, or return null if unavailable. */
export const toolCount = (entry) => Number.isFinite(entry?.tool_count)
  ? `${entry.tool_count} ${entry.tool_count === 1 ? "tool" : "tools"}` : null;

/** The chip for one server's state. `busy` shows a checking placeholder. */
export function stateChip(entry, busy = false) {
  if (busy) {
    const chip = statusChip({ tone: "ring-positive", label: "Checking…" });
    chip.setAttribute("aria-busy", "true");
    return chip;
  }
  const state = mcpState(entry);
  const tools = entry?.state === "connected" ? toolCount(entry) : null;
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

/** コンパクト行の状態をドットとスクリーンリーダー用のテキストで示す。 */
export function compactStatusDot(name) {
  return slot(() => {
    const entry = store.items[name];
    const state = isBusy(name) ? { tone: "", label: "Checking…" } : mcpState(entry);
    return el("span", { title: entry?.error },
      dot(state.tone), el("span", { class: "sr-only" }, state.label));
  });
}

/** コンパクト行に表示するツール数または短い状態テキスト。 */
export function compactStatusAside(name) {
  return slot(() => {
    if (isBusy(name)) return el("span", {}, "Checking…");
    const entry = store.items[name];
    const state = mcpState(entry);
    const label = entry?.state === "connected" ? toolCount(entry) || "connected"
      : state.tone ? "failed" : "not checked";
    return el("span", {}, label);
  });
}

/** Cached connection status for a saved server. */
export function statusOf(name) {
  return store.supported && name && Object.hasOwn(store.items, name) ? store.items[name] : null;
}

/** Redraw the header on draft changes or updates to the cached status. */
export function headerStatusSlot({ getStatus, isChecking, onCheck, onRedraw }) {
  const button = el("button", {
    class: "btn btn-icon", type: "button", "aria-label": "Check again", title: "Check again", onclick: onCheck,
  }, el("span", { "aria-hidden": "true" }, "↻"));
  const state = el("span", { class: "mcp-header-state", role: "status" });
  const line = el("span", { class: "row-status" }, state, button);
  return createSlot(() => {
    const entry = getStatus();
    const checking = isChecking();
    const { tone, label } = mcpState(entry);
    state.replaceChildren(dot(checking ? "" : tone), checking ? "Checking…" : label);
    button.disabled = checking;
    onRedraw();
    return line;
  }, true);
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
