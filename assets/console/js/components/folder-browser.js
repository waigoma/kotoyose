import { el } from "../core/dom.js";

function button(label, action, role = "") {
  return el("button", { class: `btn btn-sm path-entry${role ? ` ${role}` : ""}`, type: "button", onclick: action }, label);
}

function entryRow(entry, action) {
  return el("button", { class: "folder-row", type: "button", title: entry.path, onclick: action },
    entry.is_dir ? el("span", { class: "folder-row-icon", "aria-hidden": "true" }) : null, entry.name);
}

/**
 * Render a folder listing using the required loader. A listing can supply `current` or `path`, and either
 * `entries` or separate `directories` and `files` arrays. An empty start path asks the loader for its first listing.
 * The action callback receives a reload function scoped to the listing that supplied it.
 * @returns {{ node: HTMLElement, load: (path: string) => Promise<void>, focus: () => void }}
 */
export function folderBrowser({
  loader, start = "", initialPath, directories = true, onChoose, chooseLabel = "Choose this folder",
  chooseNote, folderActions, startLabel = "Roots", recover, pathLabel = (path) => path,
}) {
  const pathInput = el("input", {
    type: "text", class: "input input-mono path-picker-input", "aria-label": "Current folder", placeholder: "Type a path",
    autocomplete: "off", spellcheck: "false",
  });
  const pathError = el("span", { class: "path-picker-error", role: "alert" });
  const location = el("div", { class: "path-picker-location" }, pathInput, pathError,
    el("button", { type: "button", class: "path-picker-go", "aria-label": "Open this path", title: "Open this path", onclick: goTyped }, "→"));
  const status = el("p", { class: "hint", role: "status" });
  const navigation = el("div", { class: "path-picker-nav" });
  const note = el("span", { class: "path-choose-note", hidden: true });
  const chooseCurrent = button(typeof chooseLabel === "string" ? chooseLabel : "", () => {
    if (!chooseCurrent.disabled) return choose(shown);
  }, "path-choose");
  chooseCurrent.hidden = !directories;
  chooseCurrent.disabled = true;
  const choice = el("footer", { class: "path-picker-choice" }, note, chooseCurrent);
  const tools = el("div", { class: "path-picker-tools" }, navigation, choice);
  const rows = el("div", { class: "path-picker-rows" });
  const actions = el("aside", { class: "path-picker-actions" });
  const entries = el("div", { class: "path-picker-entries" }, tools, rows, actions);
  const node = el("section", { class: "card card-body stack path-picker-panel", tabindex: "-1" }, location, status, entries);
  let shown = "";
  let generation = 0;
  let choosing = false;

  function clearPathError() {
    if (!pathError.textContent) return;
    pathError.textContent = "";
    pathInput.removeAttribute("aria-invalid");
    pathInput.setAttribute("title", shown);
  }

  function goTyped() {
    const typed = pathInput.value.trim();
    if (!typed || (shown && typed === pathLabel(shown))) return;
    return load(typed, { typed: true });
  }

  async function choose(path) {
    if (choosing || !path) return;
    const run = generation;
    choosing = true;
    chooseCurrent.disabled = true;
    status.textContent = "";
    status.classList.remove("is-error");
    try {
      await onChoose?.(path);
    } catch (error) {
      if (run !== generation) return;
      status.textContent = error.message;
      status.classList.add("is-error");
    } finally {
      choosing = false;
      chooseCurrent.disabled = !shown;
    }
  }

  async function load(path, { typed = false, fallback = false } = {}) {
    const run = ++generation;
    if (!typed) {
      if (node.contains(document.activeElement)) node.focus();
      shown = "";
      chooseCurrent.disabled = true;
      note.hidden = true;
      status.classList.remove("is-error");
      status.textContent = "Loading…";
      navigation.replaceChildren();
      rows.replaceChildren();
      actions.replaceChildren();
    }
    clearPathError();
    try {
      const data = await loader(path);
      if (run !== generation) return;
      shown = data.current || data.path || "";
      pathInput.value = shown ? pathLabel(shown) : "";
      pathInput.setAttribute("title", shown);
      pathInput.scrollLeft = pathInput.scrollWidth;
      const items = data.entries || [
        ...(data.directories || []).map((entry) => ({ ...entry, is_dir: true })),
        ...(data.files || []),
      ];
      status.classList.remove("is-error");
      status.textContent = items.length === 0 ? "This directory is empty." : (data.truncated ? "The list is truncated. Type a path to go further." : "");

      chooseCurrent.disabled = !shown || choosing;
      note.hidden = true;
      if (directories && shown) {
        const hint = chooseNote?.(shown);
        note.hidden = !hint;
        note.textContent = hint ?? "";
        chooseCurrent.textContent = typeof chooseLabel === "function" ? chooseLabel(shown) : chooseLabel;
        chooseCurrent.setAttribute("title", hint ?? "");
      }
      const back = shown ? button(startLabel, () => load(start), "path-nav") : null;
      const parent = data.parent ? button("Parent directory", () => load(data.parent), "path-nav") : null;
      navigation.replaceChildren(...[back, parent].filter(Boolean));
      rows.replaceChildren(...items.filter((entry) => entry.is_dir || !directories).map((entry) =>
        entryRow(entry, () => entry.is_dir ? load(entry.path) : choose(entry.path))));
      const action = shown && folderActions?.(shown, (nextPath) => {
        if (run === generation && node.isConnected) return load(nextPath);
      });
      actions.replaceChildren(...(action ? [action] : []));
      entries.scrollTop = rows.scrollTop = 0;
      if (document.activeElement === node) entryButtons()[0]?.focus();
    } catch (error) {
      if (run !== generation) return;
      if (typed) {
        pathError.textContent = error.message;
        pathInput.setAttribute("aria-invalid", "true");
        pathInput.setAttribute("title", error.message);
        return;
      }
      if (fallback && [400, 403, 404].includes(error.status)) {
        await load(start);
        return;
      }
      status.classList.add("is-error");
      status.textContent = recover ? `Could not browse: ${error.message}` : error.message;
      if (recover) {
        const home = button(recover.label, () => load(recover.path));
        rows.replaceChildren(home);
        if (document.activeElement === node) home.focus();
      }
    }
  }

  function entryButtons() {
    return [...entries.querySelectorAll("button")].filter((item) => !item.hidden && !item.disabled && !item.closest("[hidden]"));
  }

  pathInput.addEventListener("input", clearPathError);
  pathInput.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    // The inline browser can be inside the chat composer form.
    event.preventDefault();
    event.stopPropagation();
    return goTyped();
  });
  node.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    if (event.target?.tagName === "INPUT") return;
    event.preventDefault();
    event.stopPropagation();
    const buttons = entryButtons();
    const index = buttons.indexOf(document.activeElement);
    const next = event.key === "ArrowDown" ? index + 1 : (index < 0 ? buttons.length - 1 : index - 1);
    buttons[Math.max(0, Math.min(next, buttons.length - 1))]?.focus();
  });

  const first = initialPath ?? start;
  load(first, { fallback: first !== start });
  return { node, load: (path) => load(path), focus: () => pathInput.focus() };
}
