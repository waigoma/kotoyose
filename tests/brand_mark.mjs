// The Kotoyose mark is drawn in four places; they must stay the same shape.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
const repo = process.cwd();
const read = (path) => readFileSync(join(repo, path), "utf8");
const { brandMark, brandMarkMarkup } = await import(pathToFileURL(join(repo, "assets/console/js/components/brand-mark.js")));
const paths = (text) => [...text.matchAll(/ d="([^"]+)"/g)].map((match) => match[1]);

test("pages without script carry the same markup as the module", () => {
  const markup = brandMarkMarkup();
  assert.ok(read("assets/console/login.html").includes(markup), "login.html");
  assert.ok(read("child-app/src/web/index.html").includes(markup), "the Child's index.html");
});

test("the favicon draws the same strokes and dot as the module", () => {
  const favicon = read("assets/console/brand/kotoyose.svg");
  assert.deepEqual(paths(favicon), paths(brandMarkMarkup()));
  assert.match(favicon, /<circle class="d" cx="32" cy="32" r="8"\/>/);
  assert.match(favicon, /prefers-color-scheme:dark/);
});

test("the tray draws the same geometry as the module", () => {
  const tray = read("child-app/src/mark.rs");
  for (const [x, y] of [[24.5, 6], [24.5, 58], [4.5, 9], [4.5, 55]]) {
    assert.match(tray, new RegExp(`\\(${x.toFixed(1).replace(".", "\\.")}, ${y.toFixed(1).replace(".", "\\.")}\\)`));
  }
  assert.match(tray, /const DOT: f32 = 8\.0;/);
  assert.match(tray, /const CUT: f32 = 10\.5;/);
  assert.match(tray, /const HALF_STROKE: f32 = 4\.5;/);
});

test("the element is hidden from assistive technology and styled by the brand tokens", () => {
  const mark = brandMark();
  assert.equal(mark.tagName, "SVG");
  assert.equal(mark.getAttribute("aria-hidden"), "true");
  const classes = [];
  const walk = (node) => { if (node.getAttribute?.("class")) classes.push(node.getAttribute("class")); node.children?.forEach(walk); };
  walk(mark);
  assert.deepEqual(classes, ["brand-mark", "brand-mark-mirrored", "brand-mark-k", "brand-mark-dot"]);
  const base = read("assets/console/css/base.css");
  for (const token of ["--brand-k", "--brand-mirrored", "--brand-dot"]) assert.match(base, new RegExp(`var\\(${token}\\)`));
});
