import { placePathPicker } from "../../components/path-picker.js";
import { placeFolderLoader } from "../../components/place-folder-loader.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { placeBody } from "../library-components/component-model.js";
import {
  HOST, folderChipLabel, folderDetail, folderMachines, folderMenu, looksLikePath, machineOf, placeForFolder, placeNameFor,
  shortenPath,
} from "./selection/folder-model.js";
import { emptyLine, menuGroup, menuRow, searchField } from "./selection-menu.js";
import { chooseFolder, choosePlace } from "./selection/selection-model.js";

// The machines stay in view under the recent folders, so only a few recent ones are listed before a search.
const RECENT_LIMIT = 5;
const fill = (slot, node) => slot.replaceChildren(...(node ? [node] : []));
const machineWords = (machine) => machine.id === HOST ? "this machine" : machine.label;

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
 * "Open folder…" for a machine without a folder browser: it reveals a path field and opens what is typed with one
 * button, Use inside a place or Add outside every place (`action(path)` says which).
 */
function typedFolderControl(machine, action, onPick) {
  const input = el("input", {
    type: "text", class: "input", "aria-label": `Folder path on ${machineWords(machine)}`, placeholder: "Absolute path",
    autocomplete: "off", spellcheck: "false",
  });
  const status = errorLine();
  const button = el("button", { type: "button", class: "btn btn-sm" }, "Use");
  const sync = () => {
    const typed = input.value.trim();
    const { label, note } = looksLikePath(typed) ? action(typed) : { label: "Use", note: null };
    button.textContent = label;
    if (note) button.setAttribute("title", note);
    else button.removeAttribute("title");
    status.textContent = "";
  };
  const use = async () => {
    if (!looksLikePath(input.value) || button.disabled) return;
    button.disabled = true;
    try {
      await onPick(input.value.trim());
    } catch (error) {
      status.textContent = error.message;
    } finally {
      button.disabled = false;
    }
  };
  button.addEventListener("click", use);
  input.addEventListener("input", sync);
  const fields = el("div", { hidden: true }, el("div", { class: "inline-form" }, input, button), status);
  const toggle = el("button", {
    type: "button", class: "btn btn-sm", "aria-expanded": "false", "data-menu-item": "",
    onclick: () => {
      fields.hidden = !fields.hidden;
      toggle.setAttribute("aria-expanded", String(!fields.hidden));
      if (!fields.hidden) input.focus();
    },
  }, "Open folder…");
  onEnter(input, use);
  return el("div", { class: "path-picker" }, toggle, fields);
}

/**
 * The folder popup. A search, the recent folders of every place, then one row per machine (this machine, then each
 * Child). A machine's › panel lists its places and their recent folders and ends with "Open folder…". A folder
 * inside one of the machine's places is used at once ("Use"); one outside every place is added as a new place in
 * the same step ("Add"), named after the folder. A search that reads as an absolute path offers that action on the
 * current place's machine (the Host by default).
 * @param {object} chat the chat page state; `chat.catalog` is reloaded after a place is added
 * @param {object} ui the popup's apply / attachSide / close
 * @param {{ recentFolders?: Map<string, Promise<string[]>>, children?: () => Promise<object[]> }} [cache] requests
 *   kept between openings of the popup
 */
export function folderPicker(chat, ui, { recentFolders = new Map(), children = async () => [] } = {}) {
  const { selection, catalog } = chat;
  const places = catalog.places ?? [];
  const recent = new Map();
  let machines = folderMachines(places);
  let refreshSide = null;
  const choose = (place, path) => ui.apply((sel, all) => chooseFolder(choosePlace(sel, all, place), all, path));
  const isCurrent = (place, path) => selection.place === place && selection.folder === path;
  const currentMachine = machineOf(places.find(({ name }) => name === selection.place));

  /** The place a folder outside every place would become: named after it, unique among the places. */
  const newPlaceName = (path) => placeNameFor(path, places.map((place) => place.name));

  /** What opening `path` on `machine` does: Use inside a place, Add outside every place (with the new place's name). */
  function folderAction(machine, path) {
    const place = placeForFolder(places, machine, path);
    return place ? { label: "Use", note: `In ${place.name}` } : { label: "Add", note: `New place ${newPlaceName(path)}` };
  }

  /**
   * Use `path` on `machine`: inside one of its places it is selected; outside every place it is added as a new place
   * first (the catalog is reloaded), then selected. A refused place rejects with the server's reason.
   */
  async function openFolder(machine, path) {
    const place = placeForFolder(places, machine, path);
    if (place) return choose(place.name, path);
    const name = newPlaceName(path);
    await api.putPlace(name, placeBody({ on: machine, isolation: "local", cwd: path, roots: [path], description: "" }));
    chat.catalog = await api.componentsCatalog();
    choose(name, path);
  }

  /** The search's row for a typed absolute path: Use or Add it in one step; a refusal shows under the row. */
  function useRow(machine, path) {
    if (!looksLikePath(path)) return null;
    const { label, note } = folderAction(machine, path);
    const status = errorLine();
    const row = menuRow({
      label: `${label} ${path}`, detail: label === "Add" ? note : null,
      title: `${path} on ${machineWords(machines.find(({ id }) => id === machine) ?? { id: HOST })}`,
      icon: "folder", action: true,
      onSelect: async () => {
        if (row.option.disabled) return;
        row.option.disabled = true;
        status.textContent = "";
        try {
          await openFolder(machine, path);
        } catch (error) {
          status.textContent = error.message;
          row.option.disabled = false;
        }
      },
    });
    return el("div", { class: "chat-folder-use" }, row.node, status);
  }

  /** The recent folders of a machine's places, with the current folder first when no list has it yet. */
  function machineFolders(machine) {
    const entries = machine.places.flatMap((place) => (recent.get(place.name) ?? []).map((path) => ({ place: place.name, path })));
    const here = machine.places.some(({ name }) => name === selection.place);
    if (here && selection.folder && !entries.some(({ place, path }) => isCurrent(place, path))) {
      entries.unshift({ place: selection.place, path: selection.folder });
    }
    return entries;
  }

  /** The browser's one primary action on the current folder: Use or Add, with what it would do as its note. */
  const chooser = (machine) => ({
    chooseLabel: (path) => folderAction(machine, path).label,
    chooseNote: (path) => folderAction(machine, path).note,
  });

  function openFolderControl(machine, onPick) {
    const words = machineWords(machine);
    if (machine.id === HOST) {
      return placePathPicker({
        recover: null, buttonLabel: "Open folder…", startLabel: "Home",
        title: `Folders on ${words}`, browseWhere: words, ...chooser(HOST), onChoose: onPick,
        folderActions: (path, load) => {
          const place = placeForFolder(places, HOST, path);
          return place && folderMenu({ place }).canBrowse ? newFolderControl(place.name, path, load) : null;
        },
      });
    }
    const browsable = machine.places.filter((place) => folderMenu({ place }).canBrowse);
    const place = browsable.find(({ name }) => name === selection.place) ?? browsable[0];
    if (!place) return typedFolderControl(machine, (path) => folderAction(machine.id, path), onPick);
    return placePathPicker({
      recover: null, buttonLabel: "Open folder…",
      loader: placeFolderLoader(place.name), title: `Folders on ${words}`, browseWhere: words,
      ...chooser(machine.id), onChoose: onPick,
      folderActions: (path, load) => newFolderControl(place.name, path, load),
    });
  }

  function machinePanel(machine) {
    const words = machineWords(machine);
    const pick = (path) => openFolder(machine.id, path);
    const own = searchField(`Search ${words}`, (typed) => {
      if (!looksLikePath(typed)) return;
      render();
      useSlot.querySelector("button")?.click();
    });
    const useSlot = el("div");
    const items = el("div", { class: "chat-menu-list", role: "radiogroup", "aria-label": `Folders on ${words}` });
    const render = () => {
      const typed = own.input.value.trim();
      const matches = (...values) => values.some((value) => value?.toLowerCase().includes(typed.toLowerCase()));
      const placeRows = machine.places.filter((place) => matches(place.name, place.cwd, ...(place.roots ?? []))).map((place) => {
        const root = place.roots?.[0] ?? place.cwd ?? null;
        return menuRow({
          label: place.name, detail: root && shortenPath(root, 30), title: root, icon: "place",
          checked: selection.place === place.name && !selection.folder, onSelect: () => choose(place.name, null),
        }).node;
      });
      const folderRows = machineFolders(machine).filter(({ path }) => matches(path)).map(({ place, path }) => menuRow({
        label: folderChipLabel(path), detail: folderDetail(machine.places.find(({ name }) => name === place), path),
        title: path, icon: "folder", checked: isCurrent(place, path), onSelect: () => choose(place, path),
      }).node);
      fill(useSlot, useRow(machine.id, typed));
      const groups = [useSlot.children.length ? useSlot : null, menuGroup("Places", placeRows), menuGroup("Recent", folderRows)].filter(Boolean);
      items.replaceChildren(...(groups.length ? groups : [emptyLine(typed ? "No matches" : "No folders opened here yet")]));
    };
    own.input.addEventListener("input", render);
    render();
    refreshSide = (name) => {
      if (machine.places.some((place) => place.name === name) && !items.contains(document.activeElement)) render();
    };
    const opener = openFolderControl(machine, pick);
    const toggle = opener.querySelector("button");
    toggle?.setAttribute("data-menu-item", "");
    // "Open folder…" turns the panel into the folder browser; "‹ Places" (or opening it again) turns it back.
    const view = el("div", { class: "chat-folder-panel" });
    const back = el("button", {
      type: "button", class: "chat-folder-back", "data-menu-item": "", "aria-label": `Back to the places on ${words}`,
      onclick: () => {
        if (toggle?.getAttribute("aria-expanded") === "true") toggle.click();
        else browsing(false);
        own.input.focus();
      },
    }, "‹ Places");
    const browsing = (on) => {
      if (on) view.setAttribute("data-browsing", "");
      else view.removeAttribute("data-browsing");
      back.hidden = !on;
      own.node.hidden = items.hidden = on;
    };
    browsing(false);
    toggle?.addEventListener("click", () => browsing(toggle.getAttribute("aria-expanded") === "true"));
    view.append(back, own.node, items, opener);
    return { label: `Folders on ${words}`, initialFocus: own.input, content: view };
  }

  const search = searchField("Search folders", (typed) => {
    if (!looksLikePath(typed)) return;
    render();
    useSlot.querySelector("button")?.click();
  });
  const query = () => search.input.value.trim();
  const matches = (...values) => values.some((value) => value?.toLowerCase().includes(query().toLowerCase()));
  const useSlot = el("div");
  const recentSlot = el("div");
  const machinesSlot = el("div", { class: "chat-folder-machines" });

  function renderRecent() {
    const current = selection.place;
    const entries = [...recent].sort(([a], [b]) => (b === current) - (a === current))
      .flatMap(([place, paths]) => paths.filter((path) => matches(path, place)).map((path) => ({ place, path })));
    fill(recentSlot, menuGroup("Recent", entries.slice(0, query() ? undefined : RECENT_LIMIT).map(({ place, path }) => menuRow({
      label: folderChipLabel(path), detail: places.length > 1 ? place : null, title: path, icon: "folder",
      checked: isCurrent(place, path), onSelect: () => choose(place, path),
    }).node)));
  }

  function machineRow(machine) {
    const here = machine.places.find(({ name }) => name === selection.place);
    // An offline Child cannot list or open folders: its row says so and opens nothing.
    if (!machine.online) {
      return menuRow({
        label: machine.label, detail: "offline", icon: "machine", action: true, disabled: true,
        title: `${machine.label} is offline`,
      }).node;
    }
    let open = null;
    const row = menuRow({
      label: machine.label, detail: here?.name, icon: "machine", action: true,
      title: machine.id === HOST ? "The machine Kotoyose runs on" : `Child ${machine.label}`,
      onSelect: () => open?.(),
    });
    if (here) row.option.setAttribute("data-current", "");
    open = ui.attachSide(row, () => machinePanel(machine), `Folders on ${machineWords(machine)}`);
    return row.node;
  }

  function renderMachines() {
    fill(machinesSlot, menuGroup("Workspaces", machines
      .filter((machine) => !query() || matches(machine.label, ...machine.places.map(({ name }) => name)))
      .map(machineRow)));
  }

  function render() {
    // Typing again drops a refusal for the earlier path.
    fill(useSlot, useRow(currentMachine, query()));
    renderRecent();
    renderMachines();
  }
  search.input.addEventListener("input", render);
  render();
  void children().then((list) => {
    machines = folderMachines(places, list);
    // A rebuilt row would orphan an open side panel or the focused row; the next opening shows the Children.
    if (!machinesSlot.contains(document.activeElement) && !hasOpenRow(machinesSlot)) renderMachines();
  });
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
    // Only the recent folders scroll; the machines stay under them like a footer.
    content: [search.node, el("div", { class: "chat-menu-list", role: "radiogroup", "aria-label": "Folders" }, useSlot, recentSlot), machinesSlot],
  };
}

function hasOpenRow(slot) {
  return [...slot.querySelectorAll("div")].some((node) => node.getAttribute("data-open") != null);
}
