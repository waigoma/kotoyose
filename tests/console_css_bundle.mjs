// console.css is only an ordered list of @import lines. The child app cannot follow @import (it serves one
// inlined stylesheet), so child-app/src/web.rs must concatenate the same files in the same order.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

const entry = readFileSync(new URL("../assets/console/console.css", import.meta.url), "utf8");
const imports = [...entry.matchAll(/^@import url\("([^"]+)"\);$/gm)].map((match) => match[1]);

test("console.css holds only @import lines for existing stylesheets", () => {
  assert.ok(imports.length > 0);
  const rules = entry.replace(/\/\*[\s\S]*?\*\//g, "").split("\n").map((line) => line.trim()).filter(Boolean);
  assert.equal(rules.length, imports.length, "console.css must not contain rules of its own");
  assert.deepEqual(imports.slice(0, 3), ["css/tokens.css", "css/base.css", "css/components.css"]);
  for (const path of imports) {
    assert.ok(existsSync(new URL(`../assets/console/${path}`, import.meta.url)), path);
    const css = readFileSync(new URL(`../assets/console/${path}`, import.meta.url), "utf8");
    assert.doesNotMatch(css, /@import/, `${path} must not import further files`);
  }
});

test("child app inlines the console stylesheets in import order", () => {
  const web = readFileSync(new URL("../child-app/src/web.rs", import.meta.url), "utf8");
  const included = [...web.matchAll(/include_str!\("\.\.\/\.\.\/assets\/console\/([^"]+\.css)"\)/g)].map((match) => match[1]);
  assert.deepEqual(included, imports);
});

const base = readFileSync(new URL("../assets/console/css/base.css", import.meta.url), "utf8");
const components = readFileSync(new URL("../assets/console/css/components.css", import.meta.url), "utf8");
const library = readFileSync(new URL("../assets/console/css/pages/library.css", import.meta.url), "utf8");

function rule(css, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = css.match(new RegExp(`^\\s*${escaped}\\s*\\{([^}]+)\\}`, "m"));
  assert.ok(match, `Missing CSS rule for ${selector}`);
  return match[1];
}

test("place workspace lists stretch while Browse and Remove keep their own columns", () => {
  assert.match(rule(library, ".place-workspaces"), /align-items: stretch;/);
  assert.match(rule(components, ".inline-form.path-picker-row"), /grid-template-columns: minmax\(0, 1fr\) auto;/);
  assert.match(rule(components, ".input"), /width: 100%;/);
});

test("only overlay peek bodies contain overscroll", () => {
  const containingRules = [...components.matchAll(/^([^{}\n]+)\s*\{[^{}]*overscroll-behavior:\s*contain;[^{}]*\}/gm)];
  const peekSelectors = containingRules.map((match) => match[1].trim()).filter((selector) => selector.includes(".peek-body"));
  assert.deepEqual(peekSelectors, [".peek-root:not(.is-inline) .peek-body"]);
});

test("split lists truncate names and preserve the muted 12px aside", () => {
  assert.match(rule(base, ".entity-list-pane"), /overflow-x: hidden;/);
  const title = rule(components, ".list-row.compact .row-title");
  assert.match(title, /text-overflow: ellipsis;/);
  assert.match(title, /white-space: nowrap;/);
  const aside = rule(components, ".compact-aside");
  assert.match(aside, /font-size: 12px;/);
  assert.match(aside, /color: var\(--text-3\);/);
  assert.match(aside, /flex-shrink: 0;/);
});

test("split editors get wider starting at 1600px", () => {
  assert.match(rule(base, ".main"), /max-width: 1240px;/);
  assert.match(rule(base, ".entity-split"), /grid-template-columns: 240px minmax\(0, 760px\);/);
  const wide = base.match(/@media\s*\(min-width:\s*1600px\)\s*\{([\s\S]*?)^\}/m)?.[1] ?? "";
  assert.match(rule(wide, ".main"), /max-width: 1480px;/);
  assert.match(rule(wide, ".entity-split"), /grid-template-columns: 280px minmax\(0, 1120px\);/);
});

test("editor inputs and property rows use the shared 32px height", () => {
  assert.match(rule(components, ".input"), /height: 32px;/);
  assert.match(rule(components, ".prop-rows"), /row-gap: 14px;/);
  assert.match(rule(components, ".prop-label,\n.prop-value"), /min-height: 32px;/);
});

test("property labels align with the first control in tall rows", () => {
  assert.match(rule(components, ".prop-rows"), /align-items: start;/);
  assert.match(rule(components, ".prop-label,\n.prop-value"), /align-content: center;/);
});

test("editor item lists and MCP tools use the same row and description spacing", () => {
  assert.match(rule(components, ".item-list,\n.mcp-tool-list"), /gap: 4px;/);
  assert.match(rule(components, ".settings-item-row"), /padding-block: 6px;/);
  const description = rule(components, ".settings-item-description");
  assert.match(description, /margin-top: 2px;/);
  assert.match(description, /font-size: 12px;/);
  assert.match(description, /line-height: 18px;/);
  assert.match(description, /color: var\(--text-3\);/);
});

test("picker buttons keep long labels on one line with an ellipsis", () => {
  const picker = rule(components, ".picker-button");
  assert.match(picker, /min-width: 0;/);
  assert.match(picker, /white-space: nowrap;/);
  assert.match(rule(components, ".picker-button-label"), /text-overflow: ellipsis;/);
});

test("menus opened from the editor stack above the overlay peek and below confirm dialogs", () => {
  const zIndex = (selector) => Number(rule(components, selector).match(/z-index:\s*(\d+);/)?.[1]);
  const peek = zIndex(".peek-root");
  const menu = zIndex(".search-menu");
  const confirm = zIndex(".confirm-dialog-root");
  assert.ok(menu > peek, `search menu (${menu}) above the overlay peek (${peek})`);
  assert.ok(menu < confirm, `search menu (${menu}) below confirm dialogs (${confirm})`);
});

test("search menus and More actions share flat full-width rows", () => {
  const menu = rule(components, ".search-menu");
  assert.match(menu, /position: fixed;/);
  assert.match(menu, /min-width: min\(220px, 100% - 16px\);/);
  assert.match(menu, /max-width: min\(360px, 100% - 16px\);/);
  assert.match(rule(components, ".search-menu--picker"), /width: 100%;/);
  const row = rule(components, ".search-menu .search-option");
  assert.match(row, /width: 100%;/);
  assert.match(row, /\bheight: auto;/);
  assert.match(row, /border: 0;/);
  assert.match(row, /border-radius: 0;/);
  const highlight = rule(components, ".search-menu .search-option:hover:not(:disabled),\n.search-menu .search-option:focus-visible");
  assert.match(highlight, /background: var\(--raised\);/);
  assert.doesNotMatch(components, /\.search-option\[aria-pressed/);
});

test("picker descriptions and selected item-list descriptions wrap to two lines", () => {
  const description = rule(components, ".item-list .settings-item-description,\n.search-menu .search-option .settings-item-description");
  assert.match(description, /white-space: normal;/);
  assert.match(description, /display: -webkit-box;/);
  assert.match(description, /-webkit-box-orient: vertical;/);
  assert.match(description, /-webkit-line-clamp: 2;/);
});

test("folder browsers stretch the entries and location row across the panel", () => {
  const stretch = rule(components, ".path-picker-panel > .path-picker-entries,\n.path-picker-panel > .path-picker-location");
  assert.match(stretch, /align-self: stretch;/);
  assert.match(rule(components, ".folder-dialog .path-picker-input"), /flex: 1 1 0;/);
});

test("the folder dialog fits the viewport and scrolls its rows", () => {
  assert.equal(components.match(/^\.folder-dialog\s*\{/gm)?.length, 1);
  assert.match(rule(components, ".folder-dialog"), /width: min\(560px, 100vw - 48px\);/);
  const entries = rule(components, ".folder-dialog .path-picker-entries");
  assert.match(entries, /grid-template-columns: minmax\(0, 1fr\);/);
  const rows = rule(components, ".folder-dialog .path-picker-rows");
  assert.match(rows, /height: 320px;/);
  assert.match(rows, /overflow: auto;/);
  assert.doesNotMatch(rule(components, ".peek-body"), /overflow: visible/);
});

test("Browse and Remove buttons share the 32px control height", () => {
  assert.match(rule(components, ".path-picker > .inline-form > .btn,\n.path-picker-row > .btn"), /height: 32px;/);
});

test("the editor description shows the accent ring on focus and only a hairline on hover", () => {
  assert.match(rule(components, ".editor-header > .editor-description:hover"), /box-shadow: 0 0 0 1px var\(--hairline\);/);
  assert.match(rule(components, ".editor-header > .editor-description:focus"), /box-shadow: 0 0 0 1px var\(--accent\);/);
});

test("the MCP tools toggle sits at its label's width, not the card's", () => {
  assert.match(rule(components, ".probe-toggle"), /align-self: flex-start;/);
});

test("split panes contain absolutely positioned accessible row labels at every width", () => {
  const globalRules = base.slice(0, base.indexOf("@media (min-width: 960px)"));
  assert.match(rule(globalRules, ".sr-only"), /position: absolute;/);
  for (const pane of [".entity-list-pane", ".entity-detail-pane"]) {
    assert.match(rule(globalRules, pane), /position: relative;/);
  }
});

test("desktop split pages keep the header outside two independently scrolling panes", () => {
  const desktop = base.match(/@media \(min-width: 960px\) \{([\s\S]*?)^\}/m)?.[1] ?? "";
  const main = rule(desktop, ".main--split");
  assert.match(main, /height: 100dvh;/);
  assert.match(main, /overflow: hidden;/);
  const abovePanes = rule(desktop, ".main--split > .entity-split-extra,\n  .main--split > .entity-split-notices");
  assert.match(abovePanes, /max-height: 33%;/);
  assert.match(abovePanes, /overflow-y: auto;/);
  const split = rule(desktop, ".entity-split");
  assert.match(split, /flex: 1;/);
  assert.match(split, /min-height: 0;/);
  const panes = rule(desktop, ".entity-list-pane,\n  .entity-detail-pane");
  assert.match(panes, /overflow-y: auto;/);
  assert.match(panes, /min-height: 0;/);
  assert.doesNotMatch(rule(base, ".entity-list-pane"), /max-height: 100dvh;/);
});

test("desktop split editors keep their actions visible while scrolling", () => {
  const desktop = components.match(/@media \(min-width: 960px\) \{([\s\S]*?)^\}/m)?.[1] ?? "";
  assert.match(rule(desktop, ".entity-detail-pane .peek-root.is-inline .peek-body"), /overflow: visible;/);
  const header = rule(desktop, ".entity-detail-pane .editor-header");
  assert.match(header, /position: sticky;/);
  assert.match(header, /top: 0;/);
  assert.match(header, /padding-block: 12px;/);
  assert.match(header, /border-bottom: 1px solid var\(--hairline-soft\);/);
  assert.match(header, /background: var\(--card\);/);
});

test("Chat keeps compact folder rows, inset glyphs and a larger mobile touch target", () => {
  const chat = readFileSync(new URL("../assets/console/css/pages/chat.css", import.meta.url), "utf8");
  const row = rule(chat, ".chat-selection-side .path-entry,\n.chat-selection-side .folder-row");
  assert.match(row, /height: 26px;/);
  assert.match(row, /font-size: 12\.5px;/);
  assert.match(row, /padding: 0 8px 0 29px;/);
  const icon = rule(chat, ".chat-selection-side .folder-row-icon");
  assert.match(icon, /left: 9px;/);
  assert.match(icon, /mask: var\(--chat-folder-icon\)/);
  assert.match(chat, /\.chat-selection-side \.folder-row \{ min-height: 40px; \}/);
  assert.doesNotMatch(chat, /\.path-entry(?:\.path-dir| \.place-tag)/);
});

test("the Host list search sticks only in the desktop split, where the list scrolls", () => {
  const base = readFileSync(new URL("../assets/console/css/base.css", import.meta.url), "utf8");
  const desktop = base.match(/@media \(min-width: 960px\) \{([\s\S]*?)^\}/m)?.[1] ?? "";
  assert.match(rule(desktop, ".entity-list-pane > .entity-list-search"), /position: sticky;/);
  assert.doesNotMatch(base.replace(desktop, ""), /entity-list-search \{[^}]*position: sticky;/);
});
