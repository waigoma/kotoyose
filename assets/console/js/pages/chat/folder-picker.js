import { placePathPicker } from "../../components/path-picker.js";
import { placeFolderLoader } from "../../components/place-folder-loader.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { folderChipLabel, folderMenu, looksLikePath, placeMachine, shortenPath } from "./selection/folder-model.js";
import { menuGroup, menuRow, searchField } from "./selection-menu.js";
import { chooseFolder, choosePlace } from "./selection/selection-model.js";

const RECENT_LIMIT = 8;
const fill = (slot, node) => slot.replaceChildren(...(node ? [node] : []));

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

/**
 * The folder popup: a search, the recent folders of every place, then one row per place. A place row selects
 * the place with its default folder; its › panel lists that place's folders and opens the folder browser.
 * A search that reads as an absolute path offers "Use <path>".
 */
export function folderPicker({ selection, catalog }, ui, recentFolders = new Map()) {
  const places = catalog.places ?? [];
  const recent = new Map();
  let refreshSide = null;
  const choose = (place, path) => ui.apply((sel, all) => chooseFolder(choosePlace(sel, all, place), all, path));
  const isCurrent = (place, path) => selection.place === place && selection.folder === path;
  const useRow = (place, query) => looksLikePath(query) && place
    ? menuRow({ label: `Use ${query}`, title: `${query} on ${place}`, icon: "folder", action: true, onSelect: () => choose(place, query) }).node
    : null;
  const useTyped = (place) => (query) => { if (looksLikePath(query) && place) choose(place, query); };

  const search = searchField("Search folders", useTyped(selection.place));
  const query = () => search.input.value.trim();
  const matches = (...values) => values.some((value) => value?.toLowerCase().includes(query().toLowerCase()));
  const useSlot = el("div");
  const recentSlot = el("div");
  const placesSlot = el("div");

  function renderRecent() {
    const current = selection.place;
    const entries = [...recent].sort(([a], [b]) => (b === current) - (a === current))
      .flatMap(([place, paths]) => paths.filter((path) => matches(path, place)).map((path) => ({ place, path })));
    fill(recentSlot, menuGroup("Recent", entries.slice(0, query() ? undefined : RECENT_LIMIT).map(({ place, path }) => menuRow({
      label: folderChipLabel(path), detail: places.length > 1 ? place : null, title: path, icon: "folder",
      checked: isCurrent(place, path), onSelect: () => choose(place, path),
    }).node)));
  }

  function placeRow(place) {
    const row = menuRow({
      label: place.name, detail: placeMachine(place), title: place.cwd ? `Default folder: ${place.cwd}` : null, icon: "machine",
      checked: selection.place === place.name, onSelect: () => choose(place.name, null),
    });
    ui.attachSide(row, () => placePanel(place), `Folders on ${place.name}`);
    return row.node;
  }

  function placePanel(place) {
    const { canBrowse, note } = folderMenu({ place });
    const own = searchField(`Search ${place.name}`, useTyped(place.name));
    const items = el("div", { class: "chat-menu-list", role: "radiogroup", "aria-label": `Folders on ${place.name}` });
    const render = () => {
      const typed = own.input.value.trim();
      items.replaceChildren(...[useRow(place.name, typed), ...(recent.get(place.name) ?? [])
        .filter((path) => path.toLowerCase().includes(typed.toLowerCase()))
        .map((path) => menuRow({ label: shortenPath(path), title: path, icon: "folder", checked: isCurrent(place.name, path), onSelect: () => choose(place.name, path) }).node)]
        .filter(Boolean));
    };
    own.input.addEventListener("input", render);
    render();
    refreshSide = (name) => { if (name === place.name && !items.contains(document.activeElement)) render(); };
    const browser = canBrowse ? placePathPicker({
      recover: null, buttonLabel: "Open folder…",
      loader: placeFolderLoader(place.name), title: `Folders on ${place.name}`, browseWhere: place.name,
      chooseLabel: "Use this folder", onChoose: (path) => choose(place.name, path),
      folderActions: (path, load) => newFolderControl(place.name, path, load),
    }) : null;
    browser?.querySelector("button")?.setAttribute("data-menu-item", "");
    return {
      label: `Folders on ${place.name}`, initialFocus: own.input,
      content: [own.node, items, note && el("p", { class: "chat-menu-note" }, note), browser],
    };
  }

  function render() {
    fill(useSlot, useRow(selection.place, query()));
    renderRecent();
    fill(placesSlot, menuGroup("Workspaces", places.filter((place) => matches(place.name, placeMachine(place))).map(placeRow)));
  }
  search.input.addEventListener("input", render);
  render();
  for (const place of places) {
    if (!recentFolders.has(place.name)) {
      recentFolders.set(place.name, api.recentFolders(place.name)
        .then(({ folders: paths }) => folderMenu({ recent: paths }).recent)
        .catch(() => { recentFolders.delete(place.name); return []; }));
    }
    recentFolders.get(place.name).then((paths) => {
      recent.set(place.name, paths);
      // Keep focus (and an open side panel) while requests complete.
      if (!recentSlot.contains(document.activeElement)) renderRecent();
      refreshSide?.(place.name);
    });
  }
  return {
    initialFocus: search.input, placement: "roomiest",
    content: [search.node, el("div", { class: "chat-menu-list", role: "radiogroup", "aria-label": "Folders" }, useSlot, recentSlot, placesSlot)],
  };
}
