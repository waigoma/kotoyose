import { placePathPicker } from "../../components/path-picker.js";
import { placeFolderLoader } from "../../components/place-folder-loader.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { folderMenu } from "./selection/folder-model.js";
import { chooseFolder, choosePlace } from "./selection/selection-model.js";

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
  const places = catalog.places ?? [];
  const search = el("input", { type: "search", class: "input", placeholder: "Search folders or places", "aria-label": "Search folders or places" });
  const matches = (text) => text.toLowerCase().includes(search.value.trim().toLowerCase());
  onEnter(search, () => {});
  const menu = el("div");
  const folders = el("div", { class: "stack" });
  const recent = new Map();

  function recentOption(place, path) {
    return el("button", {
      type: "button", class: "chat-selection-option", title: path,
      "aria-pressed": String(selection.place === place && selection.folder === path),
      onclick: () => choose(place, path),
    }, path, el("small", { class: "muted" }, place));
  }

  function choose(place, path) {
    apply((sel, catalog) => chooseFolder(choosePlace(sel, catalog, place), catalog, path));
  }

  let recentList;
  let active = places.find(({ name }) => name === selection.place) ?? places[0];
  function renderMenu() {
    const options = Array.from(recent, ([place, paths]) => paths
      .filter((path) => matches(`${path} ${place}`)).map((path) => recentOption(place, path))).flat();
    menu.replaceChildren(
      ...(options.length ? [el("div", { class: "chat-selection-group" }, "Recent folders"), ...options] : []),
      el("div", { class: "chat-selection-group" }, "Places"),
      ...places.filter(({ name }) => matches(name)).map((place) => el("button", {
        type: "button", class: "chat-selection-option", role: "radio", "aria-checked": String(place === active),
        onclick: () => {
          active = place;
          for (const button of Array.from(menu.querySelectorAll("button"))) {
            if (button.getAttribute("role") === "radio") button.setAttribute("aria-checked", String(button.textContent === `${place.name} ›`));
          }
          renderFolders();
        },
      }, `${place.name} ›`)),
    );
  }
  function renderPlaceRecents() {
    if (!active || !recentList) return;
    recentList.replaceChildren(...(recent.get(active.name) ?? [])
      .filter((path) => matches(`${path} ${active.name}`)).map((path) => recentOption(active.name, path)));
  }
  function renderFolders() {
    const place = active;
    recentList = el("div", { class: "chat-selection-list" });
    folders.replaceChildren(folderControls(place, selection, (path) => choose(place?.name ?? null, path), recentList));
    renderPlaceRecents();
  }
  search.addEventListener("input", () => { renderMenu(); renderPlaceRecents(); });
  renderMenu();
  renderFolders();
  for (const place of places) {
    api.recentFolders(place.name).then(({ folders: paths }) => {
      recent.set(place.name, folderMenu({ recent: paths }).recent);
      // Preserve focus and any open directory browser while requests complete.
      if (!menu.contains(document.activeElement)) renderMenu();
      if (active === place) renderPlaceRecents();
    }).catch(() => {});
  }
  return {
    initialFocus: search, placement: "roomiest",
    content: [search, el("div", { class: "chat-folder-columns" }, menu, folders)],
  };
}

function folderControls(place, selection, choose, recent) {
  const { canBrowse, note } = folderMenu({ place });
  const input = el("input", { type: "text", class: "input", "aria-label": "Folder path", placeholder: "Type a path", value: selection.place === (place?.name ?? null) ? selection.folder ?? "" : "" });
  const applyPath = () => choose(input.value);
  onEnter(input, applyPath);
  const browser = canBrowse ? placePathPicker({
    recover: null, buttonLabel: "Open folder…",
    loader: placeFolderLoader(place.name), title: `Folders on ${place.name}`, browseWhere: place.name,
    chooseLabel: "Use this folder", onChoose: choose,
    folderActions: (path, load) => newFolderControl(place.name, path, load),
  }) : null;
  return el("div", { class: "stack" },
    el("div", { class: "chat-selection-group" }, place?.name),
    recent, browser, note && el("p", { class: "hint" }, note),
    el("div", { class: "inline-form" }, input,
      el("button", { type: "button", class: "btn btn-sm", onclick: applyPath }, "Apply")),
    el("button", { type: "button", class: "chat-selection-option", onclick: () => choose(null) }, "Use default folder"));
}
