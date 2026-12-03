// Shared tool-row DOM rendering for both live and historical chat timelines.

import { chatHref } from "../executions/routes.js";
import { dot, statusChip, statusTone } from "../../components/badge.js";
import { renderDiff } from "../../components/diff-view.js";
import { notice } from "../../components/states.js";
import { el, preservingFocus } from "../../core/dom.js";
import {
  extractToolHeaderDetail,
  formatToolStatus,
  formatToolTitle,
  hasOutputDiffs,
  isEntryActive,
  isEntryFailed,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
  resolveToolKind,
  shouldShowKindBadge,
  splitPreviewLines,
} from "./tool-event.js";

export {
  isEntryActive,
  isEntryFailed,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
  resolveToolKind,
};

function renderJsonInput(input) {
  const formatted = typeof input === "string" ? input : JSON.stringify(input, null, 2);
  return el("pre", { class: "chat-tool-pre mono" }, formatted);
}

function shellWord(value) {
  const word = String(value);
  return /^[A-Za-z0-9_@%+=:,./-]+$/.test(word) ? word : "'" + word.replaceAll("'", "'\\''") + "'";
}

function renderExecuteInput(input) {
  const command = typeof input === "string" ? input : input.command ?? input.cmd;
  const shell = Array.isArray(command) ? command.map(shellWord).join(" ") : command;
  return [
    typeof input.cwd === "string" && input.cwd && el("div", { class: "chat-tool-path mono" }, input.cwd),
    typeof shell === "string" ? el("pre", { class: "chat-tool-shell mono" }, `$ ${shell}`) : renderJsonInput(input),
  ];
}

function renderEditInput(input, entry, renderDiffFn) {
  if (!input || typeof input !== "object") return renderJsonInput(input);
  const path = typeof input.path === "string"
    ? input.path
    : (typeof input.file_path === "string" ? input.file_path : undefined);

  // When output.diffs has arrived, avoid duplicating either the diff or a path already shown in Changes.
  if (hasOutputDiffs(entry)) {
    const diffsHavePath = entry.output.diffs.some((d) => typeof d?.path === "string" && d.path.length > 0);
    if (diffsHavePath || !path) return null;
    return el("div", { class: "chat-tool-path mono" }, path);
  }

  const oldText = input.old_text ?? input.old_string;
  const newText = input.new_text ?? input.new_string ?? input.content;
  const unified = input.unified ?? input.patch;

  if (unified !== undefined || oldText !== undefined || newText !== undefined) {
    return renderDiffFn({ path, old_text: oldText, new_text: newText, unified });
  }
  return renderJsonInput(input);
}

// Tool-kind -> input renderer lookup table (data-driven dispatch, no if-chain).
const INPUT_RENDERERS = Object.freeze({
  execute: renderExecuteInput,
  edit: renderEditInput,
  write: renderEditInput,
});

function renderInputSection(entry, renderDiffFn) {
  if (entry.input === undefined || entry.input === null) return null;
  const renderer = INPUT_RENDERERS[resolveToolKind(entry)] || renderJsonInput;
  const content = renderer(entry.input, entry, renderDiffFn);
  if (!content) return null;
  return el("div", { class: "chat-tool-section" },
    el("div", { class: "chat-tool-label small muted" }, "Input"),
    content);
}

function renderCollapsiblePre(text) {
  const split = splitPreviewLines(text);
  if (!split.truncated) {
    return [el("pre", { class: "chat-tool-pre mono" }, text)];
  }
  let expanded = false;
  const pre = el("pre", { class: "chat-tool-pre mono" }, split.preview);
  const toggleLabel = () => (expanded
    ? "Show less"
    : `Show more (${split.hiddenLines} more ${split.hiddenLines === 1 ? "line" : "lines"})`);
  const btn = el("button", {
    type: "button",
    class: "btn btn-sm chat-tool-more",
    "aria-expanded": "false",
  }, toggleLabel());
  btn.addEventListener("click", () => {
    expanded = !expanded;
    pre.textContent = expanded ? split.full : split.preview;
    btn.textContent = toggleLabel();
    btn.setAttribute("aria-expanded", String(expanded));
  });
  return [pre, btn];
}

function renderOutputSection(output, renderDiffFn) {
  if (!output || typeof output !== "object") return null;
  const parts = [];
  if (output.truncated === true) {
    parts.push(notice("Output truncated", { tone: "warning" }));
  }
  if (typeof output.text === "string" && output.text.length > 0) {
    parts.push(
      el("div", { class: "chat-tool-label small muted" }, "Output"),
      ...renderCollapsiblePre(output.text),
    );
  }
  if (Array.isArray(output.diffs) && output.diffs.length > 0) {
    parts.push(
      el("div", { class: "chat-tool-label small muted" }, "Changes"),
      el("div", { class: "chat-tool-diffs" }, output.diffs.map((diff) => renderDiffFn(diff))),
    );
  }
  if (!parts.length) return null;
  return el("div", { class: "chat-tool-section" }, parts);
}

function renderHeaderDetail(detail) {
  if (!detail) return null;
  if (detail.type === "path") {
    return el("span", { class: "small chat-tool-summary-text chat-tool-summary-path mono", title: detail.full },
      detail.dir ? el("span", { class: "chat-tool-path-dir muted" }, detail.dir) : null,
      el("span", { class: "chat-tool-path-name" }, detail.name));
  }
  if (detail.type === "command") {
    return el("span", { class: "small muted mono chat-tool-summary-text", title: detail.text }, detail.text);
  }
  return el("span", { class: "small muted chat-tool-summary-text" }, detail.text);
}

function delegateLinks({ conversationKey, compose }) {
  return [
    conversationKey ? el("a", { class: "btn btn-sm", href: chatHref(conversationKey) }, "Open") : null,
    compose ? el("a", {
      class: "btn btn-sm",
      href: `#/aliases/new?compose=${encodeURIComponent(JSON.stringify(compose))}`,
    }, "Save as alias") : null,
  ].filter(Boolean);
}

function buildSummaryChildren(entry) {
  const isError = isEntryFailed(entry);
  const tone = statusTone(entry.status) || (entry.status === "pending" ? "ring-warning" : "");
  const exitCode = typeof entry.output?.exit_code === "number" ? entry.output.exit_code : null;
  const truncated = entry.output?.truncated === true;
  const titleText = formatToolTitle(entry);
  const rawBadge = entry.toolKind || entry.toolName || (entry.kind === "subagent_progress" ? "subagent" : null);
  const kindBadge = shouldShowKindBadge(rawBadge, titleText) ? rawBadge : null;
  const statusLabel = formatToolStatus(entry.status);
  const isDelegate = entry.kind === "subagent_progress";
  const detailNode = renderHeaderDetail(extractToolHeaderDetail(entry));

  const statusBadge = statusLabel && (isDelegate
    ? statusChip({ tone, label: statusLabel })
    : el("span", { class: "mono small muted" }, statusLabel));
  const badges = [
    statusBadge,
    exitCode !== null
      ? el("span", { class: `mono small chat-tool-exit${isError || exitCode !== 0 ? " is-error" : ""}` }, `exit ${exitCode}`)
      : null,
    truncated ? el("span", { class: "place-tag chat-tool-truncated-tag" }, "truncated") : null,
  ].filter(Boolean);

  return [
    isDelegate && statusLabel ? null : dot(tone),
    kindBadge ? el("span", { class: "place-tag" }, kindBadge) : null,
    el("span", { class: "chat-activity-title" }, titleText),
    detailNode,
    badges.length ? el("span", { class: "chat-tool-badges" }, badges) : null,
    ...(isDelegate ? delegateLinks(entry) : []),
  ].filter(Boolean);
}

function buildBodyNode(entry, renderDiffFn) {
  const sections = [
    renderInputSection(entry, renderDiffFn),
    renderOutputSection(entry.output, renderDiffFn),
  ].filter(Boolean);
  return sections.length ? el("div", { class: "chat-tool-body" }, sections) : null;
}

function buildRowInner(entry, { isOpen = false, onToggle = null, bodyNode = null } = {}) {
  const isError = isEntryFailed(entry);
  const summaryChildren = buildSummaryChildren(entry);

  if (!bodyNode) {
    return el("div", { class: `chat-tool-row is-empty${isError ? " is-error" : ""}` },
      el("div", { class: "chat-tool-summary" }, summaryChildren));
  }

  const details = el("details", {
    class: `chat-tool-row${isError ? " is-error" : ""}`,
    open: isOpen,
  }, el("summary", { class: "chat-tool-summary" }, summaryChildren), bodyNode);

  if (typeof onToggle === "function") {
    details.addEventListener("toggle", () => onToggle(entry.id, details.open));
  }
  return details;
}

function makeRenderDiff({ computeDiff } = {}) {
  return computeDiff
    ? (spec) => renderDiff(spec, { computeDiff })
    : renderDiff;
}

/**
 * Render the expanded detail body (input, output, diffs, truncated notice) for a tool entry.
 * Reused by both collapsible timeline rows and the Trajectory inspector.
 */
export function renderToolDetail(entry, { computeDiff = null } = {}) {
  const renderDiffFn = makeRenderDiff({ computeDiff });
  return buildBodyNode(entry, renderDiffFn);
}

/**
 * Build one timeline row `<li class="chat-activity-item">` from a merged tool entry.
 * Shared between live streaming (`stream.js`) and historical turn rendering (`timeline.js`).
 */
export function buildToolRow(entry, { isOpen = false, onToggle = null, computeDiff = null } = {}) {
  const renderDiffFn = makeRenderDiff({ computeDiff });
  const bodyNode = buildBodyNode(entry, renderDiffFn);
  return el("li", { class: entry.kind === "subagent_progress" ? "chat-activity-item chat-delegate-item" : "chat-activity-item" },
    buildRowInner(entry, { isOpen, onToggle, bodyNode }));
}

/**
 * Incrementally patch an existing `<li class="chat-activity-item">` without tearing down
 * sibling rows or recomputing unchanged diff bodies.
 */
export function patchToolRow(li, prevEntry, nextEntry, { isOpen = false, onToggle = null, computeDiff = null } = {}) {
  const rowEl = li.children[0];
  const bodyChanged = !prevEntry
    || prevEntry.input !== nextEntry.input
    || prevEntry.output !== nextEntry.output
    || resolveToolKind(prevEntry) !== resolveToolKind(nextEntry);

  const isError = isEntryFailed(nextEntry);
  const summaryChildren = buildSummaryChildren(nextEntry);
  const isDetails = rowEl?.tagName === "DETAILS";

  if (!bodyChanged && rowEl) {
    const summaryEl = rowEl.children[0];
    rowEl.className = `chat-tool-row${isDetails ? "" : " is-empty"}${isError ? " is-error" : ""}`;
    if (summaryEl) preservingFocus(summaryEl, () => summaryEl.replaceChildren(...summaryChildren));
    if (isDetails) {
      rowEl.open = Boolean(isOpen);
    }
    return;
  }

  const renderDiffFn = makeRenderDiff({ computeDiff });
  const nextBodyNode = buildBodyNode(nextEntry, renderDiffFn);

  if (isDetails && nextBodyNode) {
    rowEl.className = `chat-tool-row${isError ? " is-error" : ""}`;
    rowEl.open = Boolean(isOpen);
    const summaryEl = rowEl.children[0];
    if (summaryEl) summaryEl.replaceChildren(...summaryChildren);
    const prevBodyEl = rowEl.children[1];
    if (prevBodyEl) prevBodyEl.remove();
    rowEl.append(nextBodyNode);
    return;
  }

  preservingFocus(li, () => {
    li.replaceChildren(buildRowInner(nextEntry, { isOpen, onToggle, bodyNode: nextBodyNode }));
  });
}
