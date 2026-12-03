// Roots of a place: one path per row with "+ add". A place that can browse (the catalog's `browse`) also offers
// Browse… on each row, which lists the place's folders through the folder API (the shared path picker with that
// loader), so the path is chosen on that machine. The first root is typed; Browse… narrows within the roots it has.

import { placeFolderLoader } from "../../components/place-folder-loader.js";
import { el } from "../../core/dom.js";
import { pathListEditor } from "../../components/path-list-editor.js";
import { folderMenu } from "../chat/selection/folder-model.js";
import { machineBrowsePhrase, machineFolderTitle } from "./component-model.js";

export { placeFolderLoader };

/**
 * @param {object} options
 * @param {string|null} options.place the saved place's name; null for a new place (nothing to browse yet)
 * @param {string|null} options.browse the catalog's `browse` for the place
 * @param {string} [options.on] the place's machine ("host" or "child:<name>"), which names the folder picker
 * @param {string[]} [options.value]
 * @returns {{ node: HTMLElement, read: () => string[] }} `read()` drops empty rows and keeps the order
 */
export function rootsEditor({ place = null, browse = null, on = "host", value = [] }) {
  const menu = folderMenu({ place: { browse } });
  const browsable = Boolean(place) && menu.canBrowse;
  const editor = pathListEditor({
    value,
    itemLabel: "Root",
    placeholder: "/path/to/folder",
    addLabel: "+ add",
    emptyText: "No roots yet. A place with roots limits the folders a session may use.",
    browse: browsable,
    pickerOptions: {
      title: machineFolderTitle(on),
      browseWhere: machineBrowsePhrase(on),
      ...(browsable ? { loader: placeFolderLoader(place), recover: { label: "Show the place's folders", path: "" } } : {}),
    },
  });
  const note = !browsable && menu.note ? el("p", { class: "hint" }, menu.note) : null;
  const heading = el("span", { class: "field-label" }, "Folders this place may use");
  return { node: el("div", { class: "stack" }, heading, editor.node, note), read: editor.read };
}
