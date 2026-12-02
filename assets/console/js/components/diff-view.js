// Line-level diff component without innerHTML.
// Diff computation (LCS over lines, context collapsing, and unified classification) is pure and has no DOM dependency.

import { el } from "../core/dom.js";
import { count } from "../core/format.js";

export const DIFF_LINE_LIMIT = 2000;
export const DIFF_CONTEXT_LINES = 3;
export const DIFF_COLLAPSE_THRESHOLD = 7;

function splitLines(text) {
  if (text === undefined || text === null || text === "") return [];
  const normalized = String(text).replace(/\r\n?/g, "\n");
  const trimmed = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  return trimmed === "" ? [] : trimmed.split("\n");
}

function makeSeparator(hiddenCount) {
  return {
    type: "separator",
    count: hiddenCount,
    text: `… ${hiddenCount} ${hiddenCount === 1 ? "unchanged line" : "unchanged lines"}`,
  };
}

/**
 * Collapse runs of > `threshold` unchanged `"context"` lines while preserving `context` lines around changes.
 */
export function collapseContextRuns(lines, { context = DIFF_CONTEXT_LINES, threshold = DIFF_COLLAPSE_THRESHOLD } = {}) {
  if (!Array.isArray(lines) || !lines.length) return [];
  const hasChanges = lines.some((entry) => entry.type !== "context");
  if (!hasChanges) {
    if (lines.length <= threshold) return lines;
    return [
      ...lines.slice(0, context),
      makeSeparator(lines.length - context),
    ];
  }

  const out = [];
  let idx = 0;
  while (idx < lines.length) {
    if (lines[idx].type !== "context") {
      out.push(lines[idx]);
      idx += 1;
      continue;
    }
    const start = idx;
    while (idx < lines.length && lines[idx].type === "context") {
      idx += 1;
    }
    const run = lines.slice(start, idx);
    if (run.length <= threshold) {
      out.push(...run);
      continue;
    }
    const atStart = start === 0;
    const atEnd = idx === lines.length;
    if (atStart) {
      out.push(makeSeparator(run.length - context), ...run.slice(run.length - context));
    } else if (atEnd) {
      out.push(...run.slice(0, context), makeSeparator(run.length - context));
    } else {
      out.push(
        ...run.slice(0, context),
        makeSeparator(run.length - context * 2),
        ...run.slice(run.length - context),
      );
    }
  }
  return out;
}

/**
 * Pure LCS line diff between `oldText` and `newText`.
 * Falls back to `{ mode: "fallback", ... }` when either side exceeds `DIFF_LINE_LIMIT`.
 */
export function computeLineDiff(oldText, newText) {
  const oldLines = splitLines(oldText);
  const newLines = splitLines(newText);

  if (oldLines.length > DIFF_LINE_LIMIT || newLines.length > DIFF_LINE_LIMIT) {
    return {
      mode: "fallback",
      oldText: oldText === undefined || oldText === null ? "" : String(oldText),
      newText: newText === undefined || newText === null ? "" : String(newText),
      oldLineCount: oldLines.length,
      newLineCount: newLines.length,
    };
  }

  const m = oldLines.length;
  const n = newLines.length;
  let prefix = 0;
  while (prefix < m && prefix < n && oldLines[prefix] === newLines[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < (m - prefix)
    && suffix < (n - prefix)
    && oldLines[m - 1 - suffix] === newLines[n - 1 - suffix]
  ) {
    suffix += 1;
  }

  const midA = oldLines.slice(prefix, m - suffix);
  const midB = newLines.slice(prefix, n - suffix);
  const rows = midA.length;
  const cols = midB.length;
  const stride = cols + 1;
  const dp = new Uint32Array((rows + 1) * stride);

  for (let i = rows - 1; i >= 0; i -= 1) {
    for (let j = cols - 1; j >= 0; j -= 1) {
      dp[i * stride + j] = midA[i] === midB[j]
        ? 1 + dp[(i + 1) * stride + (j + 1)]
        : Math.max(dp[(i + 1) * stride + j], dp[i * stride + (j + 1)]);
    }
  }

  const lines = [];
  for (let p = 0; p < prefix; p += 1) {
    lines.push({ type: "context", text: oldLines[p], oldLine: p + 1, newLine: p + 1 });
  }

  let i = 0;
  let j = 0;
  while (i < rows && j < cols) {
    if (midA[i] === midB[j]) {
      lines.push({
        type: "context",
        text: midA[i],
        oldLine: prefix + i + 1,
        newLine: prefix + j + 1,
      });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
      lines.push({ type: "remove", text: midA[i], oldLine: prefix + i + 1, newLine: null });
      i += 1;
    } else {
      lines.push({ type: "add", text: midB[j], oldLine: null, newLine: prefix + j + 1 });
      j += 1;
    }
  }
  while (i < rows) {
    lines.push({ type: "remove", text: midA[i], oldLine: prefix + i + 1, newLine: null });
    i += 1;
  }
  while (j < cols) {
    lines.push({ type: "add", text: midB[j], oldLine: null, newLine: prefix + j + 1 });
    j += 1;
  }

  for (let s = 0; s < suffix; s += 1) {
    const oldIdx = m - suffix + s;
    const newIdx = n - suffix + s;
    lines.push({
      type: "context",
      text: oldLines[oldIdx],
      oldLine: oldIdx + 1,
      newLine: newIdx + 1,
    });
  }

  return { mode: "lines", lines: collapseContextRuns(lines) };
}

const UNIFIED_HUNK_RE = /^@@\s+-(\d+)(?:,\d+)?\s+\+(\d+)(?:,\d+)?\s+@@/;

/** Pure classification of unified diff lines without DOM, parsing real file line numbers from @@ hunks. */
export function classifyUnifiedLines(unified) {
  if (typeof unified !== "string" || !unified.length) return [];
  const normalized = unified.replace(/\r\n?/g, "\n");
  const trimmed = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  if (!trimmed.length) return [];

  let inHunk = false;
  let oldLine = null;
  let newLine = null;

  return trimmed.split("\n").map((line) => {
    if (line.startsWith("diff ")) {
      inHunk = false;
      oldLine = null;
      newLine = null;
      return { type: "meta", text: line };
    }
    if (line.startsWith("@@")) {
      inHunk = true;
      const match = UNIFIED_HUNK_RE.exec(line);
      oldLine = match ? Number(match[1]) : null;
      newLine = match ? Number(match[2]) : null;
      return { type: "hunk", text: line };
    }
    if (!inHunk && (line.startsWith("+++ ") || line.startsWith("--- ") || line.startsWith("index "))) {
      return { type: "meta", text: line };
    }
    if (line.startsWith("+")) {
      const entry = newLine !== null
        ? { type: "add", text: line, oldLine: null, newLine }
        : { type: "add", text: line };
      if (newLine !== null) newLine += 1;
      return entry;
    }
    if (line.startsWith("-")) {
      const entry = oldLine !== null
        ? { type: "remove", text: line, oldLine, newLine: null }
        : { type: "remove", text: line };
      if (oldLine !== null) oldLine += 1;
      return entry;
    }
    const entry = oldLine !== null && newLine !== null
      ? { type: "context", text: line, oldLine, newLine }
      : { type: "context", text: line };
    if (oldLine !== null) oldLine += 1;
    if (newLine !== null) newLine += 1;
    return entry;
  });
}

const GUTTER_CHAR = Object.freeze({
  add: "+",
  remove: "-",
  context: " ",
  separator: "…",
});

const SR_LABEL = Object.freeze({
  add: "Added ",
  remove: "Removed ",
});

function renderFallbackBlocks(oldText, newText, hasOld, hasNew) {
  const blocks = [];
  if (hasOld) {
    blocks.push(
      el("div", { class: "diff-block" },
        el("div", { class: "diff-block-label small muted" }, "Old"),
        el("pre", { class: "diff-block-pre mono" }, String(oldText))),
    );
  }
  if (hasNew) {
    blocks.push(
      el("div", { class: "diff-block" },
        el("div", { class: "diff-block-label small muted" }, "New"),
        el("pre", { class: "diff-block-pre mono" }, String(newText))),
    );
  }
  return el("div", { class: "diff-fallback" },
    el("div", { class: "diff-fallback-note small muted" },
      `Diff exceeds ${count(DIFF_LINE_LIMIT)} lines; showing old and new blocks.`),
    el("div", { class: "diff-fallback-blocks" }, blocks));
}

function renderComputedLines(lines, { showLineNumbers = false } = {}) {
  return el("div", { class: "diff-lines" },
    lines.map((entry) => el("div", { class: `diff-line diff-line--${entry.type}` },
      showLineNumbers ? el("span", { class: "diff-ln diff-ln--old mono", "aria-hidden": "true" }, entry.oldLine ?? "") : null,
      showLineNumbers ? el("span", { class: "diff-ln diff-ln--new mono", "aria-hidden": "true" }, entry.newLine ?? "") : null,
      SR_LABEL[entry.type] ? el("span", { class: "sr-only" }, SR_LABEL[entry.type]) : null,
      el("span", { class: "diff-gutter mono", "aria-hidden": "true" }, GUTTER_CHAR[entry.type] || " "),
      el("span", { class: "diff-code mono" }, entry.text))));
}

function renderUnified(unified) {
  const entries = classifyUnifiedLines(unified);
  const hasRealNumbers = entries.some((entry) => entry.oldLine !== undefined || entry.newLine !== undefined);
  return el("div", { class: "diff-lines diff-lines--unified" },
    entries.map((entry) => el("div", { class: `diff-line diff-line--${entry.type}` },
      hasRealNumbers ? el("span", { class: "diff-ln diff-ln--old mono", "aria-hidden": "true" }, entry.oldLine ?? "") : null,
      hasRealNumbers ? el("span", { class: "diff-ln diff-ln--new mono", "aria-hidden": "true" }, entry.newLine ?? "") : null,
      el("span", { class: "diff-code mono" }, entry.text))));
}

/**
 * Render a file diff (`{ path, old_text, new_text, unified }`) into an HTMLElement without innerHTML.
 * Only renders fields that are present; never invents placeholders for omitted fields.
 */
export function renderDiff(spec, { computeDiff = computeLineDiff } = {}) {
  const diff = spec && typeof spec === "object" ? spec : {};
  const hasPath = typeof diff.path === "string" && diff.path.length > 0;
  const hasUnified = typeof diff.unified === "string" && diff.unified.length > 0;
  const hasOld = diff.old_text !== undefined && diff.old_text !== null;
  const hasNew = diff.new_text !== undefined && diff.new_text !== null;
  const hasFileOffset = Number.isInteger(diff.old_start) || Number.isInteger(diff.new_start);

  let body = null;
  if (hasUnified) {
    body = renderUnified(diff.unified);
  } else if (hasOld || hasNew) {
    const computed = computeDiff(diff.old_text, diff.new_text);
    if (computed.mode === "fallback") {
      body = renderFallbackBlocks(diff.old_text, diff.new_text, hasOld, hasNew);
    } else {
      const oldOffset = Number.isInteger(diff.old_start) ? diff.old_start - 1 : 0;
      const newOffset = Number.isInteger(diff.new_start) ? diff.new_start - 1 : 0;
      const adjusted = hasFileOffset
        ? computed.lines.map((line) => ({
          ...line,
          oldLine: line.oldLine != null ? line.oldLine + oldOffset : null,
          newLine: line.newLine != null ? line.newLine + newOffset : null,
        }))
        : computed.lines;
      body = renderComputedLines(adjusted, { showLineNumbers: hasFileOffset });
    }
  }

  return el("div", { class: "diff-view" },
    hasPath ? el("div", { class: "diff-head" }, el("span", { class: "diff-path mono" }, diff.path)) : null,
    body);
}
