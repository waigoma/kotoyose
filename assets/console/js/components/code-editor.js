// Code / document editor: a monospace textarea that grows with its content. Deliberately plain (no highlighting).

import { el } from "../core/dom.js";

/**
 * @param {object} options
 * @param {string} [options.value]
 * @param {string|null} [options.language] recorded as `data-language` (e.g. "markdown") for styling hooks
 * @param {boolean} [options.readOnly]
 * @param {number} [options.rows] minimum visible rows before it starts growing
 * @param {string} [options.ariaLabel]
 * @returns {{ node: HTMLTextAreaElement, read: () => string, setValue: (text: string) => void }}
 */
export function codeEditor({ value = "", language = null, readOnly = false, rows = 12, ariaLabel = "Content" } = {}) {
  const node = el("textarea", {
    class: "input input-mono textarea code-editor",
    rows,
    spellcheck: "false",
    autocapitalize: "off",
    "aria-label": ariaLabel,
    "data-language": language,
    readonly: readOnly,
  });
  node.value = value ?? "";
  const fit = () => {
    // Grow to fit instead of scrolling inside the page; the CSS min-height keeps short documents usable.
    if (!node.style || !node.isConnected) return;
    node.style.height = "auto";
    node.style.height = `${node.scrollHeight + 2}px`;
  };
  node.addEventListener("input", fit);
  if (typeof requestAnimationFrame === "function") requestAnimationFrame(fit);
  return {
    node,
    read: () => node.value,
    setValue(text) {
      node.value = text ?? "";
      fit();
    },
  };
}
