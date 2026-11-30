import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";

export function buildToolTimeline() {
  const items = new Map();
  const list = el("ul", { class: "chat-activity-list" });
  const summary = el("summary", { class: "chat-activity-summary" }, "Activity");
  const details = el("details", { class: "chat-activity", hidden: true }, summary, list);

  function render() {
    const all = [...items.values()];
    details.hidden = all.length === 0;
    if (!all.length) return;
    const active = all.filter((entry) => entry.status === "in_progress" || entry.status === "pending").length;
    const failed = all.filter((entry) => entry.status === "failed").length;
    const label = active > 0
      ? `Activity · ${active} running (${all.length} total)`
      : failed > 0
        ? `Activity · ${all.length} events (${failed} failed)`
        : `Activity · ${all.length} ${all.length === 1 ? "event" : "events"}`;
    summary.textContent = label;
    list.replaceChildren(...all.map((entry) => {
      const tone = entry.status === "failed"
        ? "negative"
        : entry.status === "completed"
          ? "positive"
          : "warning";
      return el("li", { class: "chat-activity-item" },
        dot(tone),
        entry.toolKind ? el("span", { class: "place-tag" }, entry.toolKind) : null,
        el("span", { class: "chat-activity-title" }, entry.title || entry.kind || "event"),
        entry.status ? el("span", { class: "mono small muted" }, entry.status) : null,
        entry.detail ? el("span", { class: "small muted" }, entry.detail) : null);
    }));
  }

  return {
    node: details,
    open(isOpen = true) { details.open = isOpen; },
    addEvent(ev) {
      const id = ev.tool_call_id || ev.call_id || ev.request_id || `ev-${items.size + 1}`;
      const prev = items.get(id) || {};
      items.set(id, {
        kind: ev.kind || prev.kind,
        toolKind: ev.tool_kind || ev.tool_name || prev.toolKind,
        title: ev.title || ev.summary || prev.title || ev.kind,
        status: ev.status || prev.status || (ev.kind === "tool_call" ? "in_progress" : null),
        detail: ev.kind === "tool_call_update" && ev.summary && ev.summary !== ev.status ? ev.summary : prev.detail,
      });
      render();
    },
    setHistorical(events) {
      items.clear();
      for (const ev of events || []) {
        const key = ev.payload?.tool_call_id || ev.payload?.tool_use_id || `hist-${ev.seq ?? items.size}`;
        const prev = items.get(key) || {};
        items.set(key, {
          kind: ev.kind || prev.kind,
          toolKind: ev.tool_name || prev.toolKind,
          title: ev.summary || ev.tool_name || ev.kind || prev.title,
          status: ev.kind === "tool_result" ? (ev.payload?.is_error ? "failed" : "completed") : (prev.status || null),
          detail: null,
        });
      }
      render();
    },
    count: () => items.size,
  };
}

export function buildApprovalCard(ev, onDecide) {
  const status = el("span", { class: "small muted", "aria-live": "polite" }, "Waiting for decision");
  const allowBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "Allow once");
  const rejectBtn = el("button", { type: "button", class: "btn btn-sm btn-quiet-danger" }, "Reject once");

  async function decide(decision) {
    allowBtn.disabled = true;
    rejectBtn.disabled = true;
    status.className = "small muted";
    status.textContent = "Submitting…";
    try {
      await onDecide(ev.request_id, decision);
      card.classList.add(decision === "allow_once" ? "is-allowed" : "is-rejected");
      status.textContent = decision === "allow_once" ? "Allowed" : "Rejected";
      actions.replaceChildren(status);
    } catch (err) {
      allowBtn.disabled = false;
      rejectBtn.disabled = false;
      status.className = "error";
      status.textContent = err.message || "Could not submit approval";
    }
  }

  allowBtn.addEventListener("click", () => decide("allow_once"));
  rejectBtn.addEventListener("click", () => decide("reject_once"));

  const actions = el("div", { class: "chat-approval-actions" }, allowBtn, rejectBtn, status);
  const card = el("div", { class: "chat-approval", role: "region", "aria-label": "Tool approval request" },
    el("div", { class: "chat-approval-head" },
      el("span", { class: "chip chip-state" }, dot("warning"), "Approval required"),
      ev.tool_kind ? el("span", { class: "place-tag" }, ev.tool_kind) : null),
    el("p", { class: "chat-approval-title mono" }, ev.title || ev.tool_call_id || "Tool call"),
    actions);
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
        timeline.node.hidden = !timeline.node.hidden;
        if (!timeline.node.hidden) timeline.open(true);
        return;
      }
      eventsBtn.disabled = true;
      eventsBtn.textContent = "Loading…";
      try {
        const res = await api.interactionEvents(turn.id);
        loadedEvents = true;
        const list = (res && res.items) || [];
        if (list.length) {
          timeline.setHistorical(list);
          timeline.open(true);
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
    : renderMarkdown(turn.response || "");

  nodes.push(el("article", { class: "chat-msg chat-msg--assistant" },
    timeline.node,
    el("div", { class: "chat-msg-bubble" },
      body,
      turn.status === "failed" && turn.response ? errorLine(turn.error_message || "Turn failed") : null),
    el("div", { class: "chat-msg-meta" }, rowMeta(metaParts), eventsBtn)));
  return nodes;
}
