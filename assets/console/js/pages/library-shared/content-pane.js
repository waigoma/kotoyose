// The content editor of a library entry. Prompts have one document; skills open SKILL.md or another file by path.
// Each file is readable or not on its own: one that cannot be read (too large, not UTF-8 text, …) is reported in
// place of the editor, and the other files stay editable.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { bytesLabel } from "../../core/format.js";
import { codeEditor } from "../../components/code-editor.js";
import { notice } from "../../components/states.js";

/**
 * @param {object} options
 * @param {"prompts"|"skills"} options.kind
 * @param {string} options.name
 * @param {{ content: string|null, error?: string }} options.entry the loaded entry (its main document)
 * @param {string|null} options.mainPath the main document's file name (skills: "SKILL.md"), null for prompts
 * @returns {{ node: HTMLElement, path: string|null, readOnly: string|null, isDirty: () => boolean,
 *   open: (path: string) => Promise<void>, save: () => Promise<void>, revert: () => void,
 *   onChange: (callback: () => void) => void }} `readOnly` is why the open file cannot be edited, or null
 */
export function contentPane({ kind, name, entry, mainPath }) {
  const mainProblem = () => (entry.content === null && entry.error ? entry.error : null);
  const editor = codeEditor({ value: entry.content ?? "", language: "markdown", ariaLabel: "Content", rows: 14 });
  const fileLabel = el("span", { class: "mono small muted" }, mainPath || "");
  const revert = el("button", { class: "btn btn-sm", type: "button", disabled: true }, "Revert");
  const blocked = el("div", { class: "content-blocked" });
  let path = mainPath;
  let saved = entry.content ?? "";
  let problem = mainProblem();
  // A binary file is not a failure: it is shown as information and is deletable, just not editable.
  let binaryNote = null;
  const listeners = [];
  const isMain = () => !mainPath || path === mainPath;
  const show = () => {
    editor.node.hidden = Boolean(problem);
    revert.hidden = Boolean(problem);
    // replaceChildren(null) would add the text "null".
    blocked.replaceChildren(...(binaryNote
      ? [notice(binaryNote, { tone: "info" })]
      : problem
        ? [notice(`Cannot edit ${isMain() ? "the content" : path} here: ${problem}`, { tone: "negative" })]
        : []));
  };
  const changed = () => {
    revert.disabled = Boolean(problem) || editor.read() === saved;
    for (const callback of listeners) callback();
  };
  editor.node.addEventListener("input", changed);
  revert.addEventListener("click", () => {
    editor.setValue(saved);
    changed();
  });
  show();
  return {
    node: el("section", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("div", { class: "section-heading" }, el("h3", { class: "sub-title" }, "Content"), fileLabel),
        revert),
      blocked,
      editor.node),
    get path() { return path; },
    get readOnly() { return problem; },
    isDirty: () => !problem && editor.read() !== saved,
    onChange: (callback) => listeners.push(callback),
    async open(next) {
      let text = "";
      let failure = null;
      let note = null;
      if (next === mainPath) {
        text = entry.content ?? "";
        failure = mainProblem();
      } else {
        try {
          const file = await api.skillFile(name, next);
          text = file.content ?? "";
          if (file.binary) {
            note = `Binary file · ${bytesLabel(file.size)}`;
            failure = note;
          }
        } catch (error) {
          failure = error.message;
        }
      }
      path = next;
      saved = text;
      problem = failure;
      binaryNote = note;
      fileLabel.textContent = next;
      editor.setValue(text);
      show();
      changed();
    },
    async save() {
      const text = editor.read();
      if (isMain()) await api.putLibraryContent(kind, name, text);
      else await api.putSkillFile(name, path, text);
      saved = text;
      if (isMain()) entry.content = text;
      changed();
    },
    revert: () => {
      editor.setValue(saved);
      changed();
    },
  };
}
