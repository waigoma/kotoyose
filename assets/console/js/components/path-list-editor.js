// A list of server paths, one per row, each with a Browse button (path-picker.js) and Remove.

import { el } from "../core/dom.js";
import { pathPicker } from "./path-picker.js";
import { textInput } from "./form.js";

/**
 * Adding or removing a row fires a bubbling `input` event, so a surrounding dirty tracker notices it.
 * @param {object} options
 * @param {string[]} [options.value]
 * @param {string} [options.itemLabel] accessible name of each input, numbered ("Allowed root 1")
 * @param {string} [options.placeholder]
 * @param {string} [options.addLabel]
 * @param {string} [options.emptyText] shown while the list is empty
 * @param {boolean} [options.directories] the picker chooses directories (default) rather than files
 * @param {boolean} [options.browse] offer Browse… on each row (default); false leaves plain text rows
 * @param {object} [options.pickerOptions] `loader` and `recover` of pathPicker, for a list that is not on this host
 * @returns {{ node: HTMLElement, read: () => string[] }} `read()` trims and drops empty rows
 */
export function pathListEditor({
  value = [], itemLabel = "Path", placeholder = "/path/to/directory", addLabel = "Add path", emptyText = "None.",
  directories = true, browse = true, pickerOptions = {},
} = {}) {
  const entries = [];
  const list = el("div", { class: "path-list" });
  const empty = el("p", { class: "hint" }, emptyText);
  const changed = () => list.dispatchEvent(new Event("input", { bubbles: true }));
  const render = () => {
    entries.forEach((entry, index) => entry.input.setAttribute("aria-label", `${itemLabel} ${index + 1}`));
    empty.hidden = entries.length > 0;
  };

  const addRow = (text = "") => {
    const input = textInput(text, { placeholder, "aria-label": `${itemLabel} ${entries.length + 1}` });
    const remove = el("button", { class: "btn btn-sm btn-quiet-danger", type: "button" }, "Remove");
    const row = el("div", { class: "inline-form path-picker-row" }, browse ? pathPicker(input, { directories, ...pickerOptions }) : input, remove);
    const entry = { input, row };
    remove.addEventListener("click", () => {
      entries.splice(entries.indexOf(entry), 1);
      row.remove();
      render();
      changed();
    });
    entries.push(entry);
    list.append(row);
    render();
    return entry;
  };

  for (const path of value || []) addRow(String(path ?? ""));
  render();
  const add = el("button", { class: "btn btn-sm", type: "button" }, addLabel);
  add.addEventListener("click", () => {
    const entry = addRow();
    changed();
    entry.input.focus?.();
  });

  return {
    node: el("div", { class: "list-editor-wrap" }, list, empty, el("div", {}, add)),
    read: () => entries.map(({ input }) => input.value.trim()).filter(Boolean),
  };
}
