import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import {
  buildToolRow,
  isEntryActive,
  isEntryFailed,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
  patchToolRow,
} from "./tool-row.js";

const THINKING_SUMMARY_LABEL = Object.freeze({
  streaming: "Thinking…",
  idle: "Thinking",
});

export function buildToolTimeline({ computeDiff = null } = {}) {
  const items = new Map();
  const openIds = new Set();
  let thinkingText = "";
  let thinkingState = "idle";
  let userToggledActivity = false;
  let expectedActivityOpen = false;

  const thinkingBody = el("div", { class: "chat-thinking-body" });
  const thinkingSummary = el("summary", { class: "chat-thinking-summary" }, THINKING_SUMMARY_LABEL.idle);
  const thinkingDetails = el("details", { class: "chat-thinking", hidden: true }, thinkingSummary, thinkingBody);

  const list = el("ul", { class: "chat-activity-list" });
  const summary = el("summary", { class: "chat-activity-summary" }, "Activity");
  const activityDetails = el("details", { class: "chat-activity", hidden: true }, summary, list);

  const wrapper = el("div", { class: "chat-timeline", hidden: true }, thinkingDetails, activityDetails);

  summary.addEventListener("click", () => {
    userToggledActivity = true;
  });
  activityDetails.addEventListener("toggle", () => {
    if (activityDetails.open !== expectedActivityOpen) {
      userToggledActivity = true;
    }
    expectedActivityOpen = activityDetails.open;
  });

  function setActivityOpen(nextOpen) {
    const open = Boolean(nextOpen);
    expectedActivityOpen = open;
    activityDetails.open = open;
  }

  function syncVisibility() {
    wrapper.hidden = thinkingDetails.hidden && activityDetails.hidden;
  }

  function renderThinking() {
    thinkingDetails.hidden = !thinkingText;
    thinkingSummary.textContent = THINKING_SUMMARY_LABEL[thinkingState] || THINKING_SUMMARY_LABEL.idle;
    thinkingBody.textContent = thinkingText || "";
    syncVisibility();
  }

  function handleRowToggle(id, isOpen) {
    if (!id) return;
    if (isOpen) openIds.add(id);
    else openIds.delete(id);
  }

  function updateActivitySummary() {
    const all = [...items.values()].map((item) => item.entry);
    activityDetails.hidden = all.length === 0;
    syncVisibility();
    if (!all.length) return;

    const active = all.filter(isEntryActive).length;
    const failed = all.filter(isEntryFailed).length;
    const label = active > 0
      ? `Activity · ${active} running (${all.length} total)`
      : failed > 0
        ? `Activity · ${all.length} ${all.length === 1 ? "event" : "events"} (${failed} failed)`
        : `Activity · ${all.length} ${all.length === 1 ? "event" : "events"}`;
    summary.textContent = label;
  }

  function upsertRow(key, ev) {
    const existing = items.get(key);
    const prevEntry = existing?.entry;
    const nextEntry = mergeToolEntry(prevEntry || {}, { ...ev, id: key });
    if (existing) {
      patchToolRow(existing.node, prevEntry, nextEntry, {
        isOpen: openIds.has(key),
        onToggle: handleRowToggle,
        computeDiff,
      });
      existing.entry = nextEntry;
    } else {
      const node = buildToolRow(nextEntry, {
        isOpen: openIds.has(key),
        onToggle: handleRowToggle,
        computeDiff,
      });
      items.set(key, { entry: nextEntry, node });
      list.append(node);
    }
  }

  function ingestEvent(raw, fallbackPrefix) {
    const ev = normalizeToolEvent(raw);
    if (isThinkingEvent(ev.eventKind)) {
      if (typeof ev.text === "string" && ev.text) {
        thinkingText += ev.text;
        renderThinking();
      }
      return false;
    }
    if (isIgnoredTimelineEvent(ev.eventKind)) return false;

    const key = ev.id || `${fallbackPrefix}-${items.size + 1}`;
    upsertRow(key, ev);
    return true;
  }

  return {
    node: wrapper,
    open(isOpen = true) { setActivityOpen(isOpen); },
    autoOpen() { if (!userToggledActivity) setActivityOpen(true); },
    autoCollapse() { if (!userToggledActivity && openIds.size === 0) setActivityOpen(false); },
    openThinking() { thinkingDetails.open = true; },
    setThinking(text) {
      const next = typeof text === "string" ? text : "";
      if (next === thinkingText) return;
      thinkingText = next;
      renderThinking();
    },
    setThinkingState(state) {
      const next = state === "streaming" ? "streaming" : "idle";
      if (next === thinkingState) return;
      thinkingState = next;
      thinkingSummary.textContent = THINKING_SUMMARY_LABEL[thinkingState];
    },
    addEvent(ev) {
      if (!ingestEvent(ev, "ev")) return false;
      updateActivitySummary();
      return true;
    },
    setHistorical(events) {
      items.clear();
      openIds.clear();
      list.replaceChildren();
      thinkingText = "";
      thinkingState = "idle";
      thinkingDetails.open = false;
      userToggledActivity = false;
      setActivityOpen(false);

      const mergedEntries = new Map();
      for (const raw of events || []) {
        const ev = normalizeToolEvent(raw);
        if (isThinkingEvent(ev.eventKind)) {
          if (typeof ev.text === "string" && ev.text) thinkingText += ev.text;
          continue;
        }
        if (isIgnoredTimelineEvent(ev.eventKind)) continue;
        const key = ev.id || `hist-${raw?.seq ?? mergedEntries.size + 1}`;
        mergedEntries.set(key, mergeToolEntry(mergedEntries.get(key) || {}, { ...ev, id: key }));
      }

      renderThinking();
      for (const [key, entry] of mergedEntries) {
        const node = buildToolRow(entry, {
          isOpen: false,
          onToggle: handleRowToggle,
          computeDiff,
        });
        items.set(key, { entry, node });
        list.append(node);
      }
      updateActivitySummary();
    },
    count: () => items.size,
    hasContent: () => items.size > 0 || Boolean(thinkingText),
    hasOpenRows: () => openIds.size > 0,
    isUserToggled: () => userToggledActivity,
  };
}

const APPROVAL_DECISION_META = Object.freeze({
  allow_once: Object.freeze({ className: "is-allowed", label: "Allowed", tone: "positive" }),
  reject_once: Object.freeze({ className: "is-rejected", label: "Rejected", tone: "negative" }),
});
const DEFAULT_DECIDED_META = Object.freeze({ className: "is-decided", label: "Decided", tone: "" });

export function buildApprovalCard(ev, onDecide) {
  const status = el("span", { class: "small muted", "aria-live": "polite" }, "Waiting for decision");
  const allowBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "Allow once");
  const rejectBtn = el("button", { type: "button", class: "btn btn-sm btn-quiet-danger" }, "Reject once");
  const headChip = el("span", { class: "chip chip-state" }, dot("warning"), "Approval required");
  const actions = el("div", { class: "chat-approval-actions" }, allowBtn, rejectBtn, status);
  const card = el("div", { class: "chat-approval", role: "region", "aria-label": "Tool approval request" },
    el("div", { class: "chat-approval-head" },
      headChip,
      ev.tool_kind ? el("span", { class: "place-tag" }, ev.tool_kind) : null),
    el("p", { class: "chat-approval-title mono" }, ev.title || ev.tool_call_id || "Tool call"),
    actions);

  function applyDecision(decision) {
    if (!decision) return;
    const meta = APPROVAL_DECISION_META[decision] || DEFAULT_DECIDED_META;
    card.classList.remove("is-allowed", "is-rejected", "is-decided");
    card.classList.add(meta.className);
    headChip.replaceChildren(dot(meta.tone), meta.label);
    status.className = "small muted";
    status.textContent = meta.label;
    actions.replaceChildren(status);
  }

  async function decide(decision) {
    allowBtn.disabled = true;
    rejectBtn.disabled = true;
    status.className = "small muted";
    status.textContent = "Submitting…";
    try {
      await onDecide(ev.request_id, decision);
      applyDecision(decision);
    } catch (err) {
      allowBtn.disabled = false;
      rejectBtn.disabled = false;
      status.className = "error";
      status.textContent = err.message || "Could not submit approval";
    }
  }

  allowBtn.addEventListener("click", () => decide("allow_once"));
  rejectBtn.addEventListener("click", () => decide("reject_once"));

  if (ev.decision) applyDecision(ev.decision);
  card.syncDecision = applyDecision;
  return card;
}

export function renderHistoricalTurn(turn) {
  const nodes = [];
  if (turn.prompt) {
    nodes.push(el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" },
        el("div", { class: "chat-msg-text" }, turn.prompt))));
  }
  const timeline = buildToolTimeline();
  const timelineId = turn.id != null ? `chat-timeline-${turn.id}` : null;
  if (timelineId) timeline.node.setAttribute("id", timelineId);

  let loadedEvents = false;
  let eventsBtn = null;
  if (turn.id && typeof api.interactionEvents === "function") {
    eventsBtn = el("button", {
      type: "button",
      class: "btn btn-sm chat-events-toggle",
      "aria-expanded": "false",
      "aria-controls": timelineId,
    }, "Activity");
    eventsBtn.addEventListener("click", async () => {
      if (loadedEvents) {
        if (!timeline.hasContent()) return;
        timeline.node.hidden = !timeline.node.hidden;
        const expanded = !timeline.node.hidden;
        eventsBtn.setAttribute("aria-expanded", String(expanded));
        if (expanded) {
          if (timeline.count() > 0) timeline.open(true);
          else timeline.openThinking();
        }
        return;
      }
      eventsBtn.disabled = true;
      eventsBtn.textContent = "Loading…";
      try {
        const res = await api.interactionEvents(turn.id);
        loadedEvents = true;
        const list = (res && (res.items || res.events)) || [];
        if (list.length) {
          timeline.setHistorical(list);
          if (!timeline.hasContent()) {
            eventsBtn.textContent = "No activity";
            eventsBtn.setAttribute("aria-expanded", "false");
            return;
          }
          if (timeline.count() > 0) {
            timeline.open(true);
            eventsBtn.textContent = `Activity (${timeline.count()})`;
          } else {
            timeline.openThinking();
            eventsBtn.textContent = "Thinking";
          }
          eventsBtn.setAttribute("aria-expanded", "true");
        } else {
          eventsBtn.textContent = "No activity";
          eventsBtn.setAttribute("aria-expanded", "false");
          return;
        }
      } catch {
        eventsBtn.textContent = "Activity unavailable";
        eventsBtn.setAttribute("aria-expanded", "false");
        return;
      } finally {
        eventsBtn.disabled = false;
      }
    });
  }

  const metaParts = [
    turn.model || null,
    turn.tokens_in != null || turn.tokens_out != null ? el("span", { class: "mono" }, tokenPair(turn.tokens_in, turn.tokens_out)) : null,
    turn.latency_ms != null ? el("span", { class: "mono" }, durationLabel(turn.latency_ms)) : null,
    turn.received_at ? el("span", { class: "mono" }, timeLabel(turn.received_at)) : null,
  ];
  const body = turn.status === "failed" && !turn.response
    ? errorLine(turn.error_message || "Turn failed")
    : turn.status === "stopped" && !turn.response
      ? el("span", { class: "muted small" }, "Stopped")
      : renderMarkdown(turn.response || "");

  nodes.push(el("article", { class: "chat-msg chat-msg--assistant" },
    timeline.node,
    el("div", { class: "chat-msg-bubble" },
      body,
      turn.status === "failed" && turn.response ? errorLine(turn.error_message || "Turn failed") : null,
      turn.status === "stopped" && turn.response ? el("p", { class: "muted small chat-stopped-note" }, "Stopped") : null),
    el("div", { class: "chat-msg-meta" }, rowMeta(metaParts), eventsBtn)));
  return nodes;
}
