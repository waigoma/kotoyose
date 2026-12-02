import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import {
  buildToolRow,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
} from "./tool-row.js";

export function buildToolTimeline() {
  const items = new Map();
  const openIds = new Set();
  let thinkingText = "";

  const thinkingBody = el("pre", { class: "chat-thinking-body mono" });
  const thinkingSummary = el("summary", { class: "chat-thinking-summary" }, "Thinking");
  const thinkingDetails = el("details", { class: "chat-thinking", hidden: true }, thinkingSummary, thinkingBody);

  const list = el("ul", { class: "chat-activity-list" });
  const summary = el("summary", { class: "chat-activity-summary" }, "Activity");
  const activityDetails = el("details", { class: "chat-activity", hidden: true }, summary, list);

  const wrapper = el("div", { class: "chat-timeline", hidden: true }, thinkingDetails, activityDetails);

  function syncVisibility() {
    wrapper.hidden = thinkingDetails.hidden && activityDetails.hidden;
  }

  function renderThinking() {
    thinkingDetails.hidden = !thinkingText;
    thinkingBody.textContent = thinkingText || "";
    syncVisibility();
  }

  function handleRowToggle(id, isOpen) {
    if (!id) return;
    if (isOpen) openIds.add(id);
    else openIds.delete(id);
  }

  function renderActivity() {
    const all = [...items.values()];
    activityDetails.hidden = all.length === 0;
    syncVisibility();
    if (!all.length) {
      list.replaceChildren();
      return;
    }
    const active = all.filter((entry) => entry.status === "in_progress" || entry.status === "pending").length;
    const failed = all.filter((entry) => entry.status === "failed").length;
    const label = active > 0
      ? `Activity · ${active} running (${all.length} total)`
      : failed > 0
        ? `Activity · ${all.length} events (${failed} failed)`
        : `Activity · ${all.length} ${all.length === 1 ? "event" : "events"}`;
    summary.textContent = label;
    list.replaceChildren(...all.map((entry) => buildToolRow(entry, {
      isOpen: openIds.has(entry.id),
      onToggle: handleRowToggle,
    })));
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
    const prev = items.get(key) || {};
    items.set(key, mergeToolEntry(prev, { ...ev, id: key }));
    return true;
  }

  return {
    node: wrapper,
    open(isOpen = true) { activityDetails.open = isOpen; },
    setThinking(text) {
      const next = typeof text === "string" ? text : "";
      if (next === thinkingText) return;
      thinkingText = next;
      renderThinking();
    },
    addEvent(ev) {
      if (ingestEvent(ev, "ev")) renderActivity();
    },
    setHistorical(events) {
      items.clear();
      openIds.clear();
      thinkingText = "";
      renderThinking();
      for (const ev of events || []) {
        ingestEvent(ev, `hist-${ev?.seq ?? items.size}`);
      }
      renderActivity();
    },
    count: () => items.size,
    hasContent: () => items.size > 0 || Boolean(thinkingText),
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
  let loadedEvents = false;
  let eventsBtn = null;
  if (turn.id && typeof api.interactionEvents === "function") {
    eventsBtn = el("button", { type: "button", class: "btn btn-sm chat-events-toggle" }, "Activity");
    eventsBtn.addEventListener("click", async () => {
      if (loadedEvents) {
        if (!timeline.hasContent()) return;
        timeline.node.hidden = !timeline.node.hidden;
        if (!timeline.node.hidden && timeline.count() > 0) timeline.open(true);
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
            return;
          }
          if (timeline.count() > 0) timeline.open(true);
          eventsBtn.textContent = `Activity (${list.length})`;
        } else {
          eventsBtn.textContent = "No activity";
          return;
        }
      } catch {
        eventsBtn.textContent = "Activity unavailable";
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
