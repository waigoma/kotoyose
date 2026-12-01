import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const { renderMarkdown } = await import(pathToFileURL(join(consoleDir, "js/components/markdown.js")));

// 1. Headings, formatting, lists, blockquote, table, code fence
const sample = [
  "# Heading 1",
  "",
  "Paragraph with **bold**, *italic*, ~~strike~~, and `inline_code`.",
  "",
  "> Quoted **line**",
  "",
  "- Item A",
  "- Item B",
  "",
  "1. First",
  "2. Second",
  "",
  "| Col 1 | Col 2 |",
  "| --- | --- |",
  "| val 1 | val 2 |",
  "",
  "```python",
  "print('<script>alert(1)</script>')",
  "```",
  "",
  "Safe [link](https://example.com/a) and bad [xss](javascript:alert(1)).",
].join("\n");

const root = renderMarkdown(sample);
assert.equal(root.querySelectorAll("h3").length, 1);
assert.equal(root.querySelectorAll("strong").length, 2);
assert.equal(root.querySelectorAll("em").length, 1);
assert.equal(root.querySelectorAll("del").length, 1);
assert.equal(root.querySelectorAll("blockquote").length, 1);
assert.equal(root.querySelectorAll("ul").length, 1);
assert.equal(root.querySelectorAll("ol").length, 1);
assert.equal(root.querySelectorAll("table").length, 1);
assert.equal(root.querySelectorAll("pre").length, 1);
assert.equal(root.querySelectorAll("script").length, 0);

// Copy button copies exact code text
let copied = null;
Object.defineProperty(globalThis, "navigator", {
  value: { clipboard: { writeText: async (v) => { copied = v; } } },
  configurable: true,
});
const copyBtn = root.querySelectorAll("button").find((b) => b.textContent === "Copy");
assert.ok(copyBtn);
await copyBtn.listeners.click[0]();
assert.equal(copied, "print('<script>alert(1)</script>')");

// Only https link is clickable; javascript: link stays plain text
const links = root.querySelectorAll("a");
assert.equal(links.length, 1);
assert.equal(links[0].getAttribute("href"), "https://example.com/a");
assert.equal(links[0].getAttribute("rel"), "noopener noreferrer");

// 2. Unclosed code fence mid-stream still renders cleanly
const partial = renderMarkdown("```js\nconst x = 1;");
assert.equal(partial.querySelectorAll("pre").length, 1);
assert.ok(partial.textContent.includes("const x = 1;"));

// 3. Raw HTML stays escaped as text nodes
const xss = renderMarkdown("<img src=x onerror=alert(1)>");
assert.equal(xss.querySelectorAll("img").length, 0);
assert.ok(xss.textContent.includes("<img src=x onerror=alert(1)>"));

console.log("Console markdown tests passed");
