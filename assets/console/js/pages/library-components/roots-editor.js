// Roots of a place: one path per row with "+ add". A place that can browse (the catalog's `browse`) also offers
// Browse…, which lists the place's folders through the folder API, so the path is chosen on that machine.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { textInput } from "../../components/form.js";
import { folderMenu } from "../chat/selection/folder-model.js";

/** A folder list panel for one row. `listing` is FolderListResult: { path, parent, directories: [{ name, path }] }. */
function browsePanel(place, onChoose) {
  const location = el("p", { class: "file-path mono" });
  const status = errorLine();
  const entries = el("div", { class: "path-picker-entries" });
  const panel = el("section", { class: "card card-body stack path-picker-panel", "aria-label": "Place folder browser", hidden: true },
    location, status, entries);
  let generation = 0;
  const load = async (path = null) => {
    const run = ++generation;
    status.textContent = "";
    entries.replaceChildren();
    let listing;
    try {
      listing = await api.placeFolders(place, path);
    } catch (error) {
      if (run === generation) status.textContent = error.message;
      return;
    }
    if (run !== generation) return;
    location.textContent = listing.path || "Folders this place may use";
    const choices = [
      listing.path ? el("button", { class: "btn btn-sm", type: "button", onclick: () => onChoose(listing.path) }, "Use this folder") : null,
      listing.path ? el("button", { class: "btn btn-sm", type: "button", onclick: () => load(listing.parent ?? null) }, "Up") : null,
    ];
    const directories = (listing.directories || []).map((dir) => el("button", {
      class: "btn btn-sm path-entry", type: "button", onclick: () => load(dir.path),
    }, dir.name));
    entries.replaceChildren(...choices, ...directories);
  };
  return { panel, open: () => { panel.hidden = false; load(); }, close: () => { panel.hidden = true; } };
}

/**
 * @param {object} options
 * @param {string|null} options.place the saved place's name; null for a new place (nothing to browse yet)
 * @param {string|null} options.browse the catalog's `browse` for the place
 * @param {string[]} [options.value]
 * @returns {{ node: HTMLElement, read: () => string[] }} `read()` drops empty rows and keeps the order
 */
export function rootsEditor({ place = null, browse = null, value = [] }) {
  const menu = folderMenu({ place: { browse } });
  const browsable = Boolean(place) && menu.canBrowse;
  const rows = [];
  const list = el("div", { class: "path-list" });
  const empty = el("p", { class: "hint" }, "No roots yet. A place with roots limits the folders a session may use.");
  const changed = () => list.dispatchEvent(new Event("input", { bubbles: true }));
  const renumber = () => rows.forEach((row, index) => row.input.setAttribute("aria-label", `Root ${index + 1}`));

  const addRow = (text = "") => {
    const input = textInput(text, { placeholder: "/path/to/folder", "aria-label": "Root" });
    const remove = el("button", { class: "btn btn-sm btn-quiet-danger", type: "button" }, "Remove");
    const browser = browsable ? browsePanel(place, (path) => { input.value = path; input.dispatchEvent(new Event("input", { bubbles: true })); browser.close(); }) : null;
    const browseButton = browser ? el("button", { class: "btn btn-sm", type: "button", "aria-expanded": "false",
      onclick: () => { browser.open(); } }, "Browse…") : null;
    const row = { input, node: el("div", { class: "row-stack" },
      el("div", { class: "inline-form path-picker-row" }, input, browseButton, remove),
      browser ? browser.panel : null) };
    remove.addEventListener("click", () => {
      rows.splice(rows.indexOf(row), 1);
      row.node.remove();
      renumber();
      empty.hidden = rows.length > 0;
      changed();
    });
    rows.push(row);
    list.append(row.node);
    renumber();
    empty.hidden = true;
    return row;
  };

  for (const path of value || []) addRow(String(path ?? ""));
  empty.hidden = rows.length > 0;
  const add = el("button", { class: "btn btn-sm", type: "button" }, "+ add");
  add.addEventListener("click", () => {
    const row = addRow();
    changed();
    row.input.focus?.();
  });
  return {
    node: el("div", { class: "list-editor-wrap" }, list, empty, el("div", {}, add)),
    read: () => rows.map(({ input }) => input.value.trim()).filter(Boolean),
  };
}
