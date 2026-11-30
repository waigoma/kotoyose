// Zero-dependency, DOM-only Markdown renderer for Chat messages.
// Never uses innerHTML; every string enters as a text node and only http(s) links are clickable.

import { el } from "../core/dom.js";

function safeUrl(raw) {
  const value = String(raw || "").trim();
  if (!/^https?:\/\/\S+$/i.test(value)) return null;
  try {
    const parsed = new URL(value);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}

function renderInline(text) {
  const nodes = [];
  const source = String(text || "");
  let i = 0;
  let plain = "";

  const flushPlain = () => {
    if (plain) {
      nodes.push(document.createTextNode(plain));
      plain = "";
    }
  };

  while (i < source.length) {
    // Inline code: `...`
    if (source[i] === "`") {
      const end = source.indexOf("`", i + 1);
      if (end > i + 1) {
        flushPlain();
        nodes.push(el("code", { class: "md-inline-code" }, source.slice(i + 1, end)));
        i = end + 1;
        continue;
      }
    }

    // Link: [label](url)
    if (source[i] === "[") {
      const closeBracket = source.indexOf("]", i + 1);
      if (closeBracket > i + 1 && source[closeBracket + 1] === "(") {
        const closeParen = source.indexOf(")", closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const label = source.slice(i + 1, closeBracket);
          const href = safeUrl(source.slice(closeBracket + 2, closeParen));
          if (href) {
            flushPlain();
            nodes.push(el("a", {
              class: "md-link",
              href,
              target: "_blank",
              rel: "noopener noreferrer",
            }, renderInline(label)));
            i = closeParen + 1;
            continue;
          }
        }
      }
    }

    // Bold: **text** or __text__
    if ((source.startsWith("**", i) || source.startsWith("__", i))) {
      const delim = source.slice(i, i + 2);
      const end = source.indexOf(delim, i + 2);
      if (end > i + 2) {
        flushPlain();
        nodes.push(el("strong", {}, renderInline(source.slice(i + 2, end))));
        i = end + 2;
        continue;
      }
    }

    // Strikethrough: ~~text~~
    if (source.startsWith("~~", i)) {
      const end = source.indexOf("~~", i + 2);
      if (end > i + 2) {
        flushPlain();
        nodes.push(el("del", {}, renderInline(source.slice(i + 2, end))));
        i = end + 2;
        continue;
      }
    }

    // Italic: *text* (avoid matching list bullets or stray spaces)
    if (source[i] === "*" && source[i + 1] && source[i + 1] !== " " && source[i + 1] !== "*") {
      const end = source.indexOf("*", i + 1);
      if (end > i + 1 && source[end - 1] !== " ") {
        flushPlain();
        nodes.push(el("em", {}, renderInline(source.slice(i + 1, end))));
        i = end + 1;
        continue;
      }
    }

    plain += source[i];
    i += 1;
  }

  flushPlain();
  return nodes;
}

function splitTableCells(line) {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((cell) => cell.trim());
}

function isTableSeparator(line) {
  const trimmed = line.trim();
  if (!trimmed.includes("|")) return false;
  const cells = splitTableCells(trimmed);
  return cells.length > 0 && cells.every((cell) => /^:?-{3,}:?$/.test(cell));
}

function codeBlock(code, lang) {
  const copyBtn = el("button", { type: "button", class: "btn btn-sm md-copy-btn" }, "Copy");
  copyBtn.addEventListener("click", async () => {
    try {
      if (globalThis.navigator?.clipboard?.writeText) {
        await globalThis.navigator.clipboard.writeText(code);
        copyBtn.textContent = "Copied";
        setTimeout(() => { copyBtn.textContent = "Copy"; }, 1400);
      }
    } catch {
      copyBtn.textContent = "Failed";
      setTimeout(() => { copyBtn.textContent = "Copy"; }, 1400);
    }
  });
  return el("div", { class: "md-code" },
    el("div", { class: "md-code-head" },
      el("span", { class: "mono small muted" }, lang || "text"),
      copyBtn),
    el("pre", { class: "md-pre" }, el("code", { class: "mono" }, code)));
}

function isBlockStart(lines, idx) {
  const line = lines[idx];
  if (/^\s*$/.test(line)) return true;
  if (/^(`{3,}|~{3,})/.test(line.trim())) return true;
  if (/^#{1,6}\s+/.test(line)) return true;
  if (/^(\*{3,}|-{3,}|_{3,})\s*$/.test(line.trim())) return true;
  if (/^>\s?/.test(line)) return true;
  if (/^\s*[-*+]\s+/.test(line)) return true;
  if (/^\s*\d+\.\s+/.test(line)) return true;
  if (line.includes("|") && idx + 1 < lines.length && isTableSeparator(lines[idx + 1])) return true;
  return false;
}

function parseBlocks(text) {
  const lines = String(text || "").replace(/\r\n?/g, "\n").split("\n");
  const blocks = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Blank line
    if (/^\s*$/.test(line)) {
      i += 1;
      continue;
    }

    // Fenced code block (supports unclosed fences mid-stream)
    const fenceMatch = line.trim().match(/^(`{3,}|~{3,})(.*)$/);
    if (fenceMatch) {
      const marker = fenceMatch[1][0];
      const len = fenceMatch[1].length;
      const lang = fenceMatch[2].trim().split(/\s+/)[0] || "";
      const codeLines = [];
      i += 1;
      while (i < lines.length) {
        const close = lines[i].trim();
        if (close.startsWith(marker.repeat(len)) && close.replaceAll(marker, "") === "") {
          i += 1;
          break;
        }
        codeLines.push(lines[i]);
        i += 1;
      }
      blocks.push(codeBlock(codeLines.join("\n"), lang));
      continue;
    }

    // Heading
    const headingMatch = line.match(/^(#{1,6})\s+(.*)$/);
    if (headingMatch) {
      const level = Math.min(6, Math.max(3, headingMatch[1].length + 2));
      blocks.push(el(`h${level}`, { class: `md-h md-h${headingMatch[1].length}` }, renderInline(headingMatch[2].trim())));
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^(\*{3,}|-{3,}|_{3,})\s*$/.test(line.trim())) {
      blocks.push(el("hr", { class: "md-hr" }));
      i += 1;
      continue;
    }

    // Blockquote
    if (/^>\s?/.test(line)) {
      const quoteLines = [];
      while (i < lines.length && /^>\s?/.test(lines[i])) {
        quoteLines.push(lines[i].replace(/^>\s?/, ""));
        i += 1;
      }
      blocks.push(el("blockquote", { class: "md-quote" }, parseBlocks(quoteLines.join("\n"))));
      continue;
    }

    // GFM Table
    if (line.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const headers = splitTableCells(line);
      i += 2;
      const bodyRows = [];
      while (i < lines.length && lines[i].includes("|") && !/^\s*$/.test(lines[i])) {
        bodyRows.push(splitTableCells(lines[i]));
        i += 1;
      }
      blocks.push(el("div", { class: "md-table-wrap" },
        el("table", { class: "md-table" },
          el("thead", {}, el("tr", {}, headers.map((cell) => el("th", {}, renderInline(cell))))),
          el("tbody", {}, bodyRows.map((row) =>
            el("tr", {}, headers.map((_, col) => el("td", {}, renderInline(row[col] ?? "")))))))));
      continue;
    }

    // Unordered list
    if (/^\s*[-*+]\s+/.test(line)) {
      const items = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*[-*+]\s+/, ""));
        i += 1;
      }
      blocks.push(el("ul", { class: "md-list" }, items.map((item) => el("li", {}, renderInline(item)))));
      continue;
    }

    // Ordered list
    if (/^\s*\d+\.\s+/.test(line)) {
      const items = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*\d+\.\s+/, ""));
        i += 1;
      }
      blocks.push(el("ol", { class: "md-list" }, items.map((item) => el("li", {}, renderInline(item)))));
      continue;
    }

    // Paragraph
    const paraLines = [];
    while (i < lines.length && !isBlockStart(lines, i)) {
      paraLines.push(lines[i]);
      i += 1;
    }
    if (!paraLines.length) {
      paraLines.push(lines[i]);
      i += 1;
    }
    const content = [];
    paraLines.forEach((pLine, idx) => {
      if (idx > 0) content.push(el("br"));
      content.push(...renderInline(pLine));
    });
    blocks.push(el("p", { class: "md-p" }, content));
  }

  return blocks;
}

/** Render markdown string into a container node without innerHTML. */
export function renderMarkdown(text) {
  return el("div", { class: "md-body" }, parseBlocks(text));
}
