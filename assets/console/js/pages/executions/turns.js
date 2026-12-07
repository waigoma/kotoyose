// Executions: one turn of a conversation (prompt, output, resume note) and its live event stream.

import { api } from "../../core/api.js";
import { autoChip, dot, isWakeTurn, statusTone } from "../../components/badge.js";
import { rowMeta } from "../../components/list.js";
import { errorLine } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { clockLabel, durationLabel, shortId, timeLabel, tokenPair } from "../../core/format.js";
import { generationRateDisplay } from "../../core/turn-metrics-model.js";
import { turnSessionId } from "./routes.js";

const COLLAPSE_CHAR_LIMIT = 420;
const COLLAPSE_LINE_LIMIT = 8;
const EVENT_POLL_MS = 1500;

function previewText(text) {
  const lines = text.split("\n");
  if (lines.length > COLLAPSE_LINE_LIMIT) {
    const sliced = lines.slice(0, COLLAPSE_LINE_LIMIT).join("\n");
    return sliced.length > COLLAPSE_CHAR_LIMIT ? `${sliced.slice(0, COLLAPSE_CHAR_LIMIT)}…` : `${sliced}\n…`;
  }
  return `${text.slice(0, COLLAPSE_CHAR_LIMIT)}…`;
}

function collapsibleText(text, emptyFallback = "—") {
  if (!text) {
    return el("pre", { class: "turn-text muted" }, emptyFallback);
  }
  const str = String(text);
  const isLong = str.length > COLLAPSE_CHAR_LIMIT || str.split("\n").length > COLLAPSE_LINE_LIMIT;
  if (!isLong) {
    return el("pre", { class: "turn-text" }, str);
  }

  let expanded = false;
  const collapsedStr = previewText(str);
  const pre = el("pre", { class: "turn-text" }, collapsedStr);
  const toggle = el("button", {
    type: "button",
    class: "btn btn-sm",
    "aria-expanded": "false",
  }, "Show more");
  toggle.addEventListener("click", () => {
    expanded = !expanded;
    pre.textContent = expanded ? str : collapsedStr;
    toggle.textContent = expanded ? "Show less" : "Show more";
    toggle.setAttribute("aria-expanded", expanded ? "true" : "false");
  });
  return el("div", { class: "turn-text-wrap" }, pre, el("div", {}, toggle));
}

export function computeResumeNotes(turns) {
  const firstBySid = new Map();
  const prevBySid = new Map();
  return turns.map((turn, index) => {
    const sid = turnSessionId(turn);
    let note = null;
    if (sid && prevBySid.has(sid)) {
      const prev = prevBySid.get(sid);
      note = `resumed from turn ${prev.index} (${shortId(sid)})`;
    } else if (turn.session_event === "resumed" || turn.session_event === "cache_hit") {
      note = sid ? `resumed from ${shortId(sid)}` : `resumed (${turn.session_event})`;
    }
    if (sid) {
      if (!firstBySid.has(sid)) firstBySid.set(sid, { index: index + 1, id: turn.id });
      prevBySid.set(sid, { index: index + 1, id: turn.id });
    }
    return note;
  });
}

function eventRowNode(ev) {
  return el("div", { class: "event-row" },
    el("span", { class: "mono muted" }, ev.ts ? clockLabel(ev.ts) : "—"),
    el("span", { class: "event-kind" }, ev.tool_name || ev.kind || "event"),
    el("span", { class: "event-summary" }, ev.summary || ""));
}

function turnDurationText(turn) {
  if (turn.status === "in_progress" && turn.received_at) {
    const started = Date.parse(turn.received_at);
    if (Number.isFinite(started)) return durationLabel(Date.now() - started);
  }
  return durationLabel(turn.duration_ms);
}

function turnMeta(turn) {
  const rate = generationRateDisplay(turn);
  return rowMeta(
    `started ${timeLabel(turn.received_at)}`,
    turn.completed_at ? `completed ${timeLabel(turn.completed_at)}` : null,
    `duration ${turnDurationText(turn)}`,
    `tokens ${tokenPair(turn.tokens_in, turn.tokens_out, turn.tokens_source)}`,
    rate ? el("span", { title: rate.title }, rate.text) : null,
    turn.source ? `source ${turn.source}` : null,
  );
}

function outputBlock(turn) {
  return [
    el("span", { class: "field-label" }, turn.error_message && !turn.response ? "Error" : "Output"),
    turn.status === "in_progress" && !turn.response
      ? el("pre", { class: "turn-text muted" }, "Waiting for output…")
      : collapsibleText(turn.response, turn.error_message ? "" : "(no output)"),
    turn.error_message ? errorLine(turn.error_message) : null,
  ];
}

/**
 * The "Live events" block of a running turn: polls the event feed until the turn finishes, then swaps in the final
 * status, meta and output through `onFinished`.
 */
function liveEvents(turn, { registerStream, isAlive, onFinished }) {
  const liveStatus = el("span", { class: "row-status small muted" }, dot("ring-positive"), "Streaming events…");
  const timeline = el("div", { class: "event-timeline" },
    el("span", { class: "small muted" }, "Connecting to event stream…"));
  const block = el("div", { class: "turn-block" },
    el("div", { class: "sub-head" }, el("span", { class: "field-label" }, "Live events"), liveStatus),
    timeline);

  const seenSeq = new Set();
  let lastSeq = -1;
  let hasEvents = false;
  let finalized = false;
  let timer = null;

  const appendEvent = (ev) => {
    if (!ev || seenSeq.has(ev.seq)) return;
    seenSeq.add(ev.seq);
    lastSeq = Math.max(lastSeq, ev.seq);
    const nearEnd = timeline.scrollHeight - timeline.scrollTop - timeline.clientHeight <= 40;
    if (!hasEvents) {
      hasEvents = true;
      timeline.replaceChildren();
    }
    timeline.append(eventRowNode(ev));
    if (nearEnd) timeline.scrollTop = timeline.scrollHeight;
  };

  registerStream({ close: () => { finalized = true; clearTimeout(timer); } });
  const poll = async () => {
    if (finalized || !isAlive()) return;
    try {
      const events = await api.interactionEvents(turn.id, lastSeq);
      if (finalized || !isAlive()) return;
      (events.events || events.items || []).forEach(appendEvent);
      const latest = await api.interaction(turn.id);
      if (finalized || !isAlive()) return;
      if (latest.status !== "in_progress" && latest.status !== "running") {
        finalized = true;
        onFinished(latest);
        liveStatus.replaceChildren(dot(statusTone(latest.status)), "Complete");
        return;
      }
    } catch (error) {
      if (isAlive()) liveStatus.textContent = `Polling: ${error.message}`;
    }
    if (!finalized && isAlive()) timer = setTimeout(poll, EVENT_POLL_MS);
  };

  api.interactionEvents(turn.id)
    .then((res) => {
      if (!isAlive()) return;
      const initial = (res && (res.events || res.items)) || [];
      if (initial.length > 0) initial.forEach(appendEvent);
      else if (!hasEvents) timeline.replaceChildren(el("span", { class: "small muted" }, "Waiting for events…"));
      poll();
    })
    .catch(() => {
      if (isAlive()) poll();
    });
  return block;
}

export function renderTurnCard(turn, index, resumeNote, isTarget, registerStream, isAlive) {
  const statusNode = el("span", { class: "row-status small" }, dot(statusTone(turn.status)), turn.status || "—");
  const metaNode = el("div", { class: "turn-meta" }, turnMeta(turn));
  const outputBody = el("div", { class: "turn-block" }, outputBlock(turn));

  const node = el("article", {
    class: `turn-card${isTarget ? " is-target" : ""}`,
    "data-interaction-id": String(turn.id),
  },
  el("div", { class: "turn-head" },
    el("div", { class: "turn-head-left" },
      el("span", { class: "mono small" }, `Turn ${index + 1}`),
      el("span", { class: "mono small muted" }, `#${turn.id}`),
      statusNode,
      isWakeTurn(turn) ? autoChip("Started automatically when a background agent finished") : null,
      resumeNote ? el("span", { class: "resume-note mono" }, resumeNote) : null),
    el("span", { class: "item-name" }, turn.model || "")),
  metaNode,
  el("div", { class: "turn-block" },
    el("span", { class: "field-label" }, "Prompt"),
    collapsibleText(turn.prompt, "(empty prompt)")),
  outputBody);

  if (turn.status === "in_progress") {
    node.append(liveEvents(turn, {
      registerStream,
      isAlive,
      onFinished(latest) {
        statusNode.replaceChildren(dot(statusTone(latest.status)), latest.status || "—");
        metaNode.replaceChildren(turnMeta(latest));
        outputBody.replaceChildren(
          el("span", { class: "field-label" }, "Output"),
          collapsibleText(latest.response, "(no output)"),
          latest.error_message ? errorLine(latest.error_message) : null);
      },
    }));
  }
  return node;
}
