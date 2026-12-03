import { pathPicker } from "../../components/path-picker.js";
import { placeFolderLoader } from "../../components/place-folder-loader.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { folderMenu } from "./selection/folder-model.js";
import { chooseFolder } from "./selection/selection-model.js";

function onEnter(input, action) {
  input.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    return action();
  });
}

function newFolderControl(place, current, load) {
  const input = el("input", { type: "text", class: "input", "aria-label": "New folder name" });
  const status = el("p", { class: "hint", role: "status" });
  const create = el("button", { type: "button", class: "btn btn-sm", onclick: submit }, "Create");
  const fields = el("div", { hidden: true }, el("div", { class: "inline-form" }, input, create), status);
  const toggle = el("button", {
    type: "button", class: "btn btn-sm", "aria-expanded": "false",
    onclick: () => {
      fields.hidden = !fields.hidden;
      toggle.setAttribute("aria-expanded", String(!fields.hidden));
      if (!fields.hidden) input.focus();
    },
  }, "New folder");

  async function submit() {
    const name = input.value.trim();
    if (!name || create.disabled) return;
    const separator = /\\/.test(current) ? "\\" : "/";
    const path = /[/\\]$/.test(current) ? current + name : current + separator + name;
    create.disabled = input.disabled = true;
    status.textContent = "";
    try {
      const result = await api.createPlaceFolder(place, path);
      await load(result.path);
    } catch (err) {
      status.textContent = err.message;
    } finally {
      create.disabled = input.disabled = false;
    }
  }

  onEnter(input, submit);
  return el("div", { class: "stack" }, toggle, fields);
}

export function folderPicker({ selection, catalog }, apply) {
  const place = catalog.places?.find(({ name }) => name === selection.place);
  const { canBrowse, note } = folderMenu({ place });
  const choose = (path) => apply(chooseFolder, path);
  const recent = el("div", { class: "chat-selection-list" });
  const status = el("p", { class: "hint", role: "status" });
  if (place) {
    void (async () => {
      try {
        const result = await api.recentFolders(place.name);
        recent.replaceChildren(...folderMenu({ recent: result.folders }).recent.map((path) => el("button", {
          type: "button", class: "chat-selection-option", "aria-pressed": String(selection.folder === path),
          onclick: () => choose(path),
        }, path)));
      } catch (err) {
        status.textContent = err.message;
      }
    })();
  }

  const input = el("input", { type: "text", class: "input", "aria-label": "Folder path", placeholder: "Type a path", value: selection.folder ?? "" });
  const applyPath = () => choose(input.value);
  onEnter(input, applyPath);
  const browser = canBrowse ? pathPicker(null, {
    directories: true, mode: "place", recover: null,
    loader: placeFolderLoader(place.name), title: `Folders on ${place.name}`, browseWhere: place.name,
    chooseLabel: "Use this folder", onChoose: choose,
    folderActions: (path, load) => newFolderControl(place.name, path, load),
  }) : null;
  return {
    initialFocus: browser?.querySelector("button") ?? input,
    placement: "roomiest",
    content: [
      place && el("div", { class: "chat-selection-group" }, "Recent folders"),
      recent, status, browser,
      note && el("p", { class: "hint" }, note),
      el("div", { class: "inline-form" }, input,
        el("button", { type: "button", class: "btn btn-sm", onclick: applyPath }, "Apply")),
    ],
  };
}
