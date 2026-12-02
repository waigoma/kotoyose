import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom } from "../../../../tests/support/fake-dom.mjs";
import {
  DIFF_LINE_LIMIT,
  classifyUnifiedLines,
  computeLineDiff,
  renderDiff,
} from "./diff-view.js";

test("computeLineDiff computes context, removed, and added lines without DOM", () => {
  const result = computeLineDiff("one\ntwo\nthree", "one\ntwo-updated\nfour\nthree");
  assert.equal(result.mode, "lines");
  assert.deepEqual(result.lines, [
    { type: "context", text: "one", oldLine: 1, newLine: 1 },
    { type: "remove", text: "two", oldLine: 2, newLine: null },
    { type: "add", text: "two-updated", oldLine: null, newLine: 2 },
    { type: "add", text: "four", oldLine: null, newLine: 3 },
    { type: "context", text: "three", oldLine: 3, newLine: 4 },
  ]);
});

test("computeLineDiff falls back above DIFF_LINE_LIMIT without DOM", () => {
  assert.equal(DIFF_LINE_LIMIT, 2000);
  const big = Array.from({ length: DIFF_LINE_LIMIT + 1 }, (_, i) => `line ${i}`).join("\n");
  const result = computeLineDiff(big, "changed");
  assert.equal(result.mode, "fallback");
  assert.equal(result.oldLineCount, DIFF_LINE_LIMIT + 1);
  assert.equal(result.newLineCount, 1);
});

test("classifyUnifiedLines categorizes diff headers, hunks, additions, deletions, and context", () => {
  const parsed = classifyUnifiedLines("--- a/f.js\n+++ b/f.js\n@@ -1,2 +1,2 @@\n same\n-old\n+new");
  assert.deepEqual(parsed, [
    { type: "meta", text: "--- a/f.js" },
    { type: "meta", text: "+++ b/f.js" },
    { type: "hunk", text: "@@ -1,2 +1,2 @@" },
    { type: "context", text: " same", oldLine: 1, newLine: 1 },
    { type: "remove", text: "-old", oldLine: 2, newLine: null },
    { type: "add", text: "+new", oldLine: null, newLine: 2 },
  ]);
});

const isDiffLine = (el) => el.className.split(/\s+/).includes("diff-line");

test("renders_added_and_removed_lines", () => {
  installFakeDom();
  const node = renderDiff({
    path: "src/<app>.js",
    old_text: "const a = 1;\nconst b = 2;\n<script>alert(1)</script>",
    new_text: "const a = 1;\nconst b = 3;\nconst c = 4;",
  });

  assert.ok(node.textContent.includes("src/<app>.js"));
  const lines = node.querySelectorAll("div").filter(isDiffLine);
  const removed = lines.filter((el) => el.className.includes("diff-line--remove"));
  const added = lines.filter((el) => el.className.includes("diff-line--add"));
  const context = lines.filter((el) => el.className.includes("diff-line--context"));

  assert.equal(context.length, 1);
  assert.equal(removed.length, 2);
  assert.equal(added.length, 2);
  assert.ok(removed.some((el) => el.textContent.includes("-") && el.textContent.includes("const b = 2;")));
  assert.ok(removed.some((el) => el.textContent.includes("<script>alert(1)</script>")));
  assert.ok(added.some((el) => el.textContent.includes("+") && el.textContent.includes("const b = 3;")));
  assert.ok(added.some((el) => el.textContent.includes("+") && el.textContent.includes("const c = 4;")));
  assert.ok(removed.every((el) => el.querySelectorAll("span").some((s) => s.className.includes("sr-only") && s.textContent.includes("Removed"))));
  assert.ok(added.every((el) => el.querySelectorAll("span").some((s) => s.className.includes("sr-only") && s.textContent.includes("Added"))));
  assert.equal(
    lines[0].querySelectorAll("span").filter((s) => s.className.includes("diff-ln")).length,
    0,
    "Snippet old_text/new_text without file offsets must omit misleading hunk-relative line numbers",
  );
  assert.equal(node.querySelectorAll("script").length, 0, "Untrusted text must stay textContent");
});

test("computeLineDiff collapses unchanged runs > 7 lines keeping 3 context lines", () => {
  const oldLines = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`);
  const newLines = [...oldLines];
  newLines[14] = "line 15 changed";

  const result = computeLineDiff(oldLines.join("\n"), newLines.join("\n"));
  assert.equal(result.mode, "lines");
  const separators = result.lines.filter((entry) => entry.type === "separator");
  assert.equal(separators.length, 2);
  assert.equal(separators[0].count, 11);
  assert.equal(separators[0].text, "… 11 unchanged lines");
  assert.equal(separators[1].count, 12);
  assert.equal(separators[1].text, "… 12 unchanged lines");

  const contexts = result.lines.filter((entry) => entry.type === "context");
  assert.deepEqual(contexts.map((c) => c.oldLine), [12, 13, 14, 16, 17, 18]);

  installFakeDom();
  const node = renderDiff({ old_text: oldLines.join("\n"), new_text: newLines.join("\n") });
  const sepNodes = node.querySelectorAll("div").filter((el) => el.className.includes("diff-line--separator"));
  assert.equal(sepNodes.length, 2);
  assert.ok(sepNodes[0].textContent.includes("… 11 unchanged lines"));
});

test("classifyUnifiedLines treats ---/+++ inside hunks as remove/add, not meta", () => {
  const parsed = classifyUnifiedLines([
    "diff --git a/a.sql b/a.sql",
    "--- a/a.sql",
    "+++ b/a.sql",
    "@@ -1,3 +1,3 @@",
    " select 1;",
    "--- old sql comment",
    "----",
    "+++i",
  ].join("\n"));
  assert.deepEqual(parsed, [
    { type: "meta", text: "diff --git a/a.sql b/a.sql" },
    { type: "meta", text: "--- a/a.sql" },
    { type: "meta", text: "+++ b/a.sql" },
    { type: "hunk", text: "@@ -1,3 +1,3 @@" },
    { type: "context", text: " select 1;", oldLine: 1, newLine: 1 },
    { type: "remove", text: "--- old sql comment", oldLine: 2, newLine: null },
    { type: "remove", text: "----", oldLine: 3, newLine: null },
    { type: "add", text: "+++i", oldLine: null, newLine: 2 },
  ]);
});

test("falls_back_for_huge_input", () => {
  installFakeDom();
  const hugeOld = Array.from({ length: 2005 }, (_, i) => `old line ${i}`).join("\n");
  const hugeNew = Array.from({ length: 2005 }, (_, i) => `new line ${i}`).join("\n");
  const node = renderDiff({ path: "big.txt", old_text: hugeOld, new_text: hugeNew });

  const lineRows = node.querySelectorAll("div").filter(isDiffLine);
  assert.equal(lineRows.length, 0, "Huge diff must not compute line-by-line LCS rows");
  const pres = node.querySelectorAll("pre");
  assert.equal(pres.length, 2, "Fallback must render separate old and new blocks");
  assert.ok(node.textContent.includes("Old"));
  assert.ok(node.textContent.includes("New"));
  assert.ok(pres[0].textContent.includes("old line 0"));
  assert.ok(pres[1].textContent.includes("new line 2004"));
});

test("renderDiff renders unified diff as-is with colouring and omits absent path", () => {
  installFakeDom();
  const node = renderDiff({
    unified: "@@ -1 +1 @@\n-before\n+after",
  });

  const pathHeaders = node.querySelectorAll("div").filter((el) => el.className.includes("diff-head"));
  assert.equal(pathHeaders.length, 0, "Absent path must not invent a placeholder header");
  const lines = node.querySelectorAll("div").filter(isDiffLine);
  assert.equal(lines.length, 3);
  assert.ok(lines[0].className.includes("diff-line--hunk"));
  assert.ok(lines[1].className.includes("diff-line--remove"));
  assert.ok(lines[2].className.includes("diff-line--add"));
  assert.equal(lines[1].querySelectorAll("span").find((s) => s.className.includes("diff-code"))?.textContent, "-before");
  assert.equal(lines[2].querySelectorAll("span").find((s) => s.className.includes("diff-code"))?.textContent, "+after");
});

test("diff-view drops trailing empty line from trailing newline and uses real file line numbers from unified hunks", () => {
  const computed = computeLineDiff("line three\n", "line three (edited)\n");
  assert.equal(computed.mode, "lines");
  assert.equal(computed.lines.length, 2, "Trailing newline must not create a bogus trailing empty context line");
  assert.equal(computed.lines[0].type, "remove");
  assert.equal(computed.lines[1].type, "add");

  const parsed = classifyUnifiedLines("@@ -3,2 +3,2 @@\n-line three\n+line three (edited)\n reviewed\n");
  assert.equal(parsed.length, 4, "Unified diff trailing newline must not emit trailing empty context line");
  assert.equal(parsed[1].oldLine, 3);
  assert.equal(parsed[2].newLine, 3);
  assert.equal(parsed[3].oldLine, 4);
  assert.equal(parsed[3].newLine, 4);

  installFakeDom();
  const node = renderDiff({
    path: "notes.txt",
    unified: "@@ -3,2 +3,2 @@\n-line three\n+line three (edited)\n reviewed\n",
  });
  const diffLines = node.querySelectorAll("div").filter(isDiffLine);
  assert.equal(diffLines.length, 4);
  const removeOldLn = diffLines[1].querySelectorAll("span").find((s) => s.className.includes("diff-ln--old"));
  const addNewLn = diffLines[2].querySelectorAll("span").find((s) => s.className.includes("diff-ln--new"));
  assert.equal(removeOldLn?.textContent, "3");
  assert.equal(addNewLn?.textContent, "3");
});
