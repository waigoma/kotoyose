import { noticeDividerModel, stripNotices } from "./agent-notice.js";
import { hasUserMessage } from "./rewind-model.js";
// Tool timeline, approval card, and historical turn view components (pure view — never calls fetch directly).

import { runTargetLabel } from "./helpers.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { renderMarkdown } from "../../components/markdown.js";
import {
  finalizeToolEntryForTurnStatus,
  formatActivitySummary,
  overlayAgentEntry,
  reconstructTextFromEvents,
} from "./tool-event.js";
import { TURN_STATUS, resolveHistoricalTurnStatus } from "./turn-status.js";
import {
  buildToolRow,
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

export function buildToolTimeline({ computeDiff = null, onActivityToggle = null } = {}) {
  const items = new Map();
  const openIds = new Set();
  let pendingLazyEntries = null;
  let thinkingText = "";
  let thinkingState = "idle";
  let userToggledActivity = false;
  let expectedActivityOpen = false;
  let hasFailedEntry = false;

  const thinkingBody = el("div", { class: "chat-thinking-body" });
  const thinkingSummary = el("summary", { class: "chat-thinking-summary" }, THINKING_SUMMARY_LABEL.idle);
  const thinkingDetails = el("details", { class: "chat-thinking", hidden: true }, thinkingSummary, thinkingBody);

  const list = el("ul", { class: "chat-activity-list" });
  const summary = el("summary", { class: "chat-activity-summary" }, "Activity");
  const activityDetails = el("details", { class: "chat-activity", hidden: true }, summary, list);

  const wrapper = el("div", { class: "chat-timeline", hidden: true }, thinkingDetails, activityDetails);

  function materializeLazyRows() {
    if (!pendingLazyEntries) return;
    const entries = pendingLazyEntries;
    pendingLazyEntries = null;
    for (const [key, entry] of entries) {
      const node = buildToolRow(entry, {
        isOpen: false,
        onToggle: handleRowToggle,
        computeDiff,
      });
      items.set(key, { entry, node });
      list.append(node);
    }
  }

  summary.addEventListener("click", () => {
    userToggledActivity = true;
  });
  activityDetails.addEventListener("toggle", () => {
    if (activityDetails.open !== expectedActivityOpen) {
      userToggledActivity = true;
    }
    expectedActivityOpen = activityDetails.open;
    if (activityDetails.open) materializeLazyRows();
    if (typeof onActivityToggle === "function") onActivityToggle(activityDetails.open);
  });

  function setActivityOpen(nextOpen) {
    const open = Boolean(nextOpen);
    expectedActivityOpen = open;
    if (open) materializeLazyRows();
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

  function allEntries() {
    if (pendingLazyEntries) return [...pendingLazyEntries.values()];
    return [...items.values()].map((item) => item.entry);
  }

  function updateActivitySummary() {
    const all = allEntries();
    activityDetails.hidden = all.length === 0;
    syncVisibility();
    if (!all.length) {
      hasFailedEntry = false;
      activityDetails.className = "chat-activity";
      return;
    }

    hasFailedEntry = all.some(isEntryFailed);
    activityDetails.className = hasFailedEntry ? "chat-activity is-error" : "chat-activity";
    summary.textContent = formatActivitySummary(all);
  }

  function upsertRow(key, ev) {
    materializeLazyRows();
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
    autoCollapse() {
      if (userToggledActivity || openIds.size > 0) return;
      // Keep Activity open when any tool failed so failures are never hidden silently.
      if (hasFailedEntry) {
        setActivityOpen(true);
        return;
      }
      setActivityOpen(false);
    },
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
    finalizeTurn(turnStatus) {
      let changed = false;
      if (pendingLazyEntries) {
        for (const [key, entry] of pendingLazyEntries) {
          const next = finalizeToolEntryForTurnStatus(entry, turnStatus);
          if (next !== entry) {
            pendingLazyEntries.set(key, next);
            changed = true;
          }
        }
      } else {
        for (const [key, item] of items) {
          const next = finalizeToolEntryForTurnStatus(item.entry, turnStatus);
          if (next !== item.entry) {
            patchToolRow(item.node, item.entry, next, {
              isOpen: openIds.has(key),
              onToggle: handleRowToggle,
              computeDiff,
            });
            item.entry = next;
            changed = true;
          }
        }
      }
      if (changed) updateActivitySummary();
    },
    syncAgents(agents) {
      if (!Array.isArray(agents) || !agents.length) return false;
      const byConv = new Map();
      for (const agent of agents) {
        if (agent?.conversation_id) byConv.set(agent.conversation_id, agent);
      }
      if (!byConv.size) return false;
      let changed = false;
      if (pendingLazyEntries) {
        for (const [key, entry] of pendingLazyEntries) {
          const agent = entry.conversationKey ? byConv.get(entry.conversationKey) : null;
          if (!agent) continue;
          const next = overlayAgentEntry(entry, agent);
          if (next !== entry) {
            pendingLazyEntries.set(key, next);
            changed = true;
          }
        }
      } else {
        for (const [key, item] of items) {
          const agent = item.entry.conversationKey ? byConv.get(item.entry.conversationKey) : null;
          if (!agent) continue;
          const next = overlayAgentEntry(item.entry, agent);
          if (next !== item.entry) {
            patchToolRow(item.node, item.entry, next, {
              isOpen: openIds.has(key),
              onToggle: handleRowToggle,
              computeDiff,
            });
            item.entry = next;
            changed = true;
          }
        }
      }
      if (changed) updateActivitySummary();
      return changed;
    },
    setHistorical(events, { lazy = false, turnStatus = null } = {}) {
      items.clear();
      openIds.clear();
      pendingLazyEntries = null;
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
      if (turnStatus) {
        for (const [key, entry] of mergedEntries) {
          const finalized = finalizeToolEntryForTurnStatus(entry, turnStatus);
          if (finalized !== entry) mergedEntries.set(key, finalized);
        }
      }

      renderThinking();
      const anyFailed = [...mergedEntries.values()].some(isEntryFailed);
      if (lazy && !anyFailed) {
        pendingLazyEntries = mergedEntries;
      } else {
        for (const [key, entry] of mergedEntries) {
          const node = buildToolRow(entry, {
            isOpen: false,
            onToggle: handleRowToggle,
            computeDiff,
          });
          items.set(key, { entry, node });
          list.append(node);
        }
      }
      updateActivitySummary();
      if (anyFailed) setActivityOpen(true);
    },
    count: () => (pendingLazyEntries ? pendingLazyEntries.size : items.size),
    hasFailed: () => hasFailedEntry,
    hasContent: () => (pendingLazyEntries ? pendingLazyEntries.size : items.size) > 0 || Boolean(thinkingText),
    hasOpenRows: () => openIds.size > 0,
    isUserToggled: () => userToggledActivity,
    isActivityOpen: () => Boolean(activityDetails.open),
  };
}

const APPROVAL_DECISION_META = Object.freeze({
  allow_once: Object.freeze({ className: "is-allowed", label: "Allowed", tone: "positive" }),
  allow_for_session: Object.freeze({ className: "is-allowed", label: "Allowed for this session", tone: "positive" }),
  reject_once: Object.freeze({ className: "is-rejected", label: "Rejected", tone: "negative" }),
});
const DEFAULT_DECIDED_META = Object.freeze({ className: "is-decided", label: "Decided", tone: "" });

export function buildApprovalCard(ev, onDecide) {
  const status = el("span", { class: "small muted", "aria-live": "polite" }, "Waiting for decision");
  const allowBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "Allow once");
  const rejectBtn = el("button", { type: "button", class: "btn btn-sm btn-quiet-danger" }, "Reject once");
  const headChip = el("span", { class: "chip chip-state" }, dot("warning"), "Approval required");
  const sessionBtn = el("button", { type: "button", class: "btn btn-sm", onclick: () => decide("allow_for_session") }, "Allow for this session");
  const buttons = [allowBtn, sessionBtn, rejectBtn];
  const actions = el("div", { class: "chat-approval-actions" }, buttons, status);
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
    for (const button of buttons) button.disabled = true;
    status.className = "small muted";
    status.textContent = "Submitting…";
    try {
      await onDecide(ev.request_id, decision);
      applyDecision(decision);
    } catch (err) {
      for (const button of buttons) button.disabled = false;
      status.className = "error";
      status.textContent = err.message;
    }
  }

  allowBtn.addEventListener("click", () => decide("allow_once"));
  rejectBtn.addEventListener("click", () => decide("reject_once"));

  if (ev.decision) applyDecision(ev.decision);
  card.syncDecision = applyDecision;
  return card;
}

function renderBubbleContent(turn, events) {
  const status = resolveHistoricalTurnStatus(turn, events);
  const reconstructed = Array.isArray(events) ? reconstructTextFromEvents(events) : null;
  const responseText = reconstructed !== null ? reconstructed : (turn.response || "");

  if (status === TURN_STATUS.FAILED) {
    const err = errorLine(turn.error_message || "Turn failed");
    return responseText ? [renderMarkdown(responseText), err] : [err];
  }
  if (status === TURN_STATUS.STOPPED) {
    const note = responseText
      ? el("p", { class: "muted small chat-stopped-note" }, "Stopped")
      : el("span", { class: "muted small" }, "Stopped");
    return responseText ? [renderMarkdown(responseText), note] : [note];
  }
  if (!responseText) {
    return [el("span", { class: "muted small" }, "(empty response)")];
  }
  return [renderMarkdown(responseText)];
}

export function buildNoticeDivider(model) {
  if (!model) return null;
  const toneClass = model.tone === "negative" ? " is-error" : "";
  return el("div", { class: `chat-handoff-divider chat-notice-divider${toneClass}` },
    el("div", { class: "chat-handoff-summary chat-handoff-summary--static" },
      el("span", { class: "chat-handoff-label chat-notice-label" },
        el("span", { class: "chat-notice-glyph", "aria-hidden": "true" }, "ⓘ"),
        " ",
        model.text)));
}

export function buildWakeStatusDivider(model) {
  if (!model) return null;
  const toneClass = model.isError ? " is-error" : " is-paused";
  return el("div", {
    class: `chat-handoff-divider chat-notice-divider chat-notice-divider--status${toneClass}`,
    role: "status",
  },
    el("div", { class: "chat-handoff-summary chat-handoff-summary--static" },
      el("span", { class: "chat-handoff-label chat-notice-label" },
        el("span", { class: "chat-notice-glyph", "aria-hidden": "true" }, "ⓘ"),
        " ",
        model.text)));
}

export function renderHistoricalTurn(turn, { initialEvents = null, loadEvents = null, catalog = null, agents = null } = {}) {
  const nodes = [];
  const divider = noticeDividerModel(turn);
  if (divider) {
    nodes.push(buildNoticeDivider(divider));
  }
  if (hasUserMessage(turn)) {
    const cleanPrompt = stripNotices(turn.prompt || "");
    nodes.push(el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" },
        el("div", { class: "chat-msg-text" }, cleanPrompt || "Attachment"))));
  }

  let latestAgents = Array.isArray(agents) ? agents : null;
  let loadedEvents = false;
  let eventsBtn = null;
  const bubble = el("div", { class: "chat-msg-bubble" });

  const timeline = buildToolTimeline({
    onActivityToggle(isOpen) {
      if (eventsBtn) eventsBtn.setAttribute("aria-expanded", String(Boolean(isOpen)));
    },
  });
  const timelineId = turn.id != null ? `chat-timeline-${turn.id}` : null;
  if (timelineId) timeline.node.setAttribute("id", timelineId);

  function syncToggleLabel() {
    if (!eventsBtn) return;
    if (!timeline.hasContent()) {
      eventsBtn.textContent = "No activity";
      eventsBtn.setAttribute("aria-expanded", "false");
      return;
    }
    if (timeline.count() > 0) {
      eventsBtn.textContent = `Activity (${timeline.count()})`;
      eventsBtn.setAttribute("aria-expanded", String(timeline.isActivityOpen()));
    } else {
      eventsBtn.textContent = "Thinking";
      eventsBtn.setAttribute("aria-expanded", String(!timeline.node.hidden));
    }
  }

  const target = el("div", { class: "chat-run-target small muted", hidden: true });
  const modelMeta = turn.model && !turn.model.startsWith("adhoc:") ? el("span", {}, turn.model) : null;
  function showTarget(label) {
    target.textContent = label ?? "";
    target.hidden = !label;
    if (modelMeta) modelMeta.hidden = Boolean(label);
  }
  function applyLoadedEvents(list, { expand = false } = {}) {
    const event = (list ?? []).findLast((item) => (item.kind ?? item.payload?.type) === "run_target");
    const label = runTargetLabel(event?.payload ?? event ?? turn._turnRecord?.runTarget, catalog);
    showTarget(label);
    loadedEvents = true;
    bubble.replaceChildren(...renderBubbleContent(turn, list));
    if (list.length) {
      const turnStatus = resolveHistoricalTurnStatus(turn, list);
      timeline.setHistorical(list, { lazy: !expand, turnStatus });
      if (latestAgents) timeline.syncAgents(latestAgents);
      if (expand && timeline.hasContent()) {
        if (timeline.count() > 0) timeline.open(true);
        else timeline.openThinking();
      }
    }
    syncToggleLabel();
  }

  if (turn.id != null && typeof loadEvents === "function") {
    eventsBtn = el("button", {
      type: "button",
      class: "btn btn-sm chat-events-toggle",
      "aria-expanded": "false",
      "aria-controls": timelineId,
    }, "Activity");
    eventsBtn.addEventListener("click", async () => {
      if (loadedEvents) {
        if (!timeline.hasContent()) return;
        if (timeline.count() > 0) {
          const nextOpen = !timeline.isActivityOpen();
          timeline.node.hidden = false;
          timeline.open(nextOpen);
          eventsBtn.setAttribute("aria-expanded", String(nextOpen));
        } else {
          timeline.node.hidden = !timeline.node.hidden;
          const expanded = !timeline.node.hidden;
          eventsBtn.setAttribute("aria-expanded", String(expanded));
          if (expanded) timeline.openThinking();
        }
        return;
      }
      eventsBtn.disabled = true;
      eventsBtn.textContent = "Loading…";
      try {
        const result = await loadEvents(turn.id);
        if (result?.status === "failed") {
          eventsBtn.textContent = "Activity unavailable";
          eventsBtn.setAttribute("aria-expanded", "false");
          return;
        }
        const list = Array.isArray(result) ? result : (result?.items || result?.events || []);
        applyLoadedEvents(list, { expand: true });
      } catch {
        eventsBtn.textContent = "Activity unavailable";
        eventsBtn.setAttribute("aria-expanded", "false");
      } finally {
        eventsBtn.disabled = false;
      }
    });
  }

  const liveTarget = runTargetLabel(turn._turnRecord?.runTarget, catalog);
  showTarget(liveTarget);
  bubble.replaceChildren(...renderBubbleContent(turn, initialEvents));
  if (Array.isArray(initialEvents)) {
    applyLoadedEvents(initialEvents, { expand: false });
  } else if (Array.isArray(turn._turnRecord?.events) && turn._turnRecord.events.length > 0) {
    applyLoadedEvents(turn._turnRecord.events, { expand: false });
  }

  const metaParts = [
    modelMeta,
    turn.tokens_in != null || turn.tokens_out != null ? el("span", { class: "mono" }, tokenPair(turn.tokens_in, turn.tokens_out)) : null,
    turn.latency_ms != null ? el("span", { class: "mono" }, durationLabel(turn.latency_ms)) : null,
    turn.received_at ? el("span", { class: "mono" }, timeLabel(turn.received_at)) : null,
  ];

  const assistantNode = el("article", { class: "chat-msg chat-msg--assistant" },
    target, timeline.node,
    bubble,
    el("div", { class: "chat-msg-meta" }, rowMeta(metaParts), eventsBtn));

  assistantNode.hydrateEvents = (items) => {
    if (!Array.isArray(items) || loadedEvents) return false;
    applyLoadedEvents(items, { expand: false });
    return true;
  };
  assistantNode.syncAgents = (nextAgents) => {
    latestAgents = Array.isArray(nextAgents) ? nextAgents : null;
    return timeline.syncAgents(latestAgents);
  };

  nodes.push(assistantNode);
  return nodes;
}
