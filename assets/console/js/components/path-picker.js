import { api } from "../core/api.js";
import { el } from "../core/dom.js";

/**
 * @param {HTMLInputElement} input
 * @param {object} [options]
 * @param {boolean} [options.directories] choose directories (and show only them) rather than files
 * @param {string} [options.start] the path listed when the input is empty
 * @param {string} [options.initialPath] the path to open regardless of the current input value
 * @param {(path: string) => Promise<object>} [options.loader] lists one path as `{ current, parent, entries }` (or
 *   `directories` / `files`; `truncated` adds a note). Defaults to the host's file browser.
 * @param {{ label: string, path: string }|null} [options.recover] the recovery button, or null to show the error alone
 * @param {(path: string) => unknown} [options.onChoose] handle selection outside the picker; in the place picker a
 *   rejected promise shows its message under the toolbar
 * @param {string|((path: string) => string)} [options.chooseLabel] label for selecting the current directory
 * @param {(path: string) => string|null} [options.chooseNote] the place picker's muted note after that button (also
 *   its title), e.g. the place a folder would become
 * @param {(path: string, reload: (path: string) => Promise<void>|undefined) => HTMLElement} [options.folderActions]
 *   controls for the current directory; reload applies only while that listing is current
 * @param {string} [options.title] the panel's accessible name, which says whose folders it lists
 * @param {boolean} [options.popover] open the panel as a dialog floating under the input (Escape, an outside click or
 *   the choose button closes it and focus returns to Browse…), not inline below it
 * @param {string} [options.browseWhere] where the folders are, for the button's name: "Browse <browseWhere> for <label>"
 * @param {string} [options.startLabel] the place picker's button back to its first listing ("Roots" by default)
 * @param {(path: string) => string} [options.pathLabel] how the current folder is written above the list (in full by
 *   default; the full path stays in its title)
 */
// A layer with its own Escape (a confirm dialog or another dialog opened over the editor, or the tag editor's draft)
// keeps it even while the folder popover is open; the editor or peek that holds the picker does not count.
function ownedByAnotherLayer(target, root) {
  if (!target || root.contains(target)) return false;
  for (let node = target; node && node !== root; node = node.parentElement) {
    if (node.classList?.contains("tag-chips")) return true;
    const role = node.getAttribute?.("role");
    if ((role === "dialog" || role === "alertdialog") && !node.contains(root)) return true;
  }
  return false;
}

export function pathPicker(input, options) {
  return createPathPicker(input, { ...options, mode: "input" });
}

/**
 * Browse a place's directories without binding the selection to an input. The current folder is a path field: a
 * typed or pasted path is opened with Enter or →, and one that cannot be opened says so in the same line. A folder
 * clicked in the list becomes the current one; the toolbar's primary button chooses it.
 * @param {NonNullable<Parameters<typeof pathPicker>[1]> & {onChoose: (path: string) => unknown}} options
 *   The caller applies the chosen path in the required onChoose callback.
 * @returns {HTMLElement} The browse button and its expandable directory panel.
 * @throws {TypeError} If onChoose is missing or is not a function.
 */
export function placePathPicker({ onChoose, ...options } = {}) {
  if (typeof onChoose !== "function") throw new TypeError("placePathPicker requires onChoose to be a function");
  return createPathPicker(null, { ...options, directories: true, mode: "place", onChoose });
}

function createPathPicker(input, {
  directories = false, start = "", loader = (path) => api.browse(path),
  onChoose = null, chooseLabel = "Choose this directory", chooseNote = () => null, mode = "input", folderActions = null,
  recover = { label: "Go to home directory", path: "~" }, title = "Server file browser", browseWhere = "server paths", buttonLabel = "Browse…", startLabel = "Roots",
  pathLabel = (path) => path, initialPath, popover = false,
} = {}) {
  const label = input?.getAttribute("aria-label");
  const browse = el("button", {
    class: "btn btn-sm", type: "button", "aria-expanded": "false",
    "aria-label": mode === "place" ? `Browse folders on ${browseWhere}`
      : label ? `Browse ${browseWhere} for ${label}` : null,
  }, buttonLabel);
  const placeMode = mode === "place";
  const pathInput = placeMode ? el("input", {
    type: "text", class: "input input-mono path-picker-input", "aria-label": "Current folder", placeholder: "Type a path",
    autocomplete: "off", spellcheck: "false",
  }) : null;
  // A path that cannot be opened is reported over the end of the field, so nothing below it moves.
  const pathError = placeMode ? el("span", { class: "path-picker-error", role: "alert" }) : null;
  const location = placeMode
    ? el("div", { class: "path-picker-location" }, pathInput, pathError,
      el("button", { type: "button", class: "path-picker-go", "aria-label": "Open this path", title: "Open this path", onclick: () => goTyped() }, "→"))
    : el("p", { class: "file-path mono" });
  const status = el("p", { class: "hint", role: "status" });
  let shown = "";
  const entries = el("div", { class: "path-picker-entries" });
  const panel = el("section", {
    class: popover ? "card card-body stack path-picker-panel path-picker-popover" : "card card-body stack path-picker-panel",
    hidden: true, role: popover ? "dialog" : null,
    "aria-label": popover ? "Choose a folder" : title, tabindex: "-1",
  }, location, status, entries);

  let generation = 0;
  // A popover closes on a press outside the picker; the press itself moves focus, so focus is left where it went.
  // A picker that has left the page drops the listener on the next press, since nothing else would.
  const onOutsidePress = (event) => {
    if (!root.isConnected) {
      document.removeEventListener("pointerdown", onOutsidePress, true);
      return;
    }
    if (!root.contains(event.target)) close();
  };
  // In popover mode Escape closes the popover wherever focus is, even after Tab has left the picker. The capturing
  // listener is only registered while the popover is open, and an IME's Escape (isComposing) is left to the input.
  const onEscape = (event) => {
    if (!root.isConnected) {
      document.removeEventListener("keydown", onEscape, true);
      return;
    }
    if (event.key !== "Escape" || event.isComposing || panel.hidden) return;
    if (ownedByAnotherLayer(event.target, root)) return;
    event.preventDefault();
    event.stopPropagation();
    close();
    browse.focus();
  };
  function close() {
    generation++;
    panel.hidden = true;
    browse.setAttribute("aria-expanded", "false");
    if (popover) {
      document.removeEventListener("pointerdown", onOutsidePress, true);
      document.removeEventListener("keydown", onEscape, true);
    }
  }

  function choose(path) {
    if (onChoose) return onChoose(path);
    input.value = path;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
    close();
    if (popover) browse.focus();
    else input.focus();
  }

  function button(label, action, kind, role = null) {
    return el("button", { class: role ? `btn btn-sm path-entry ${role}` : "btn btn-sm path-entry", type: "button", onclick: action },
      label, kind ? el("span", { class: "place-tag" }, kind) : null);
  }

  function showPathError(message) {
    pathError.textContent = message;
    pathInput.setAttribute("aria-invalid", "true");
    pathInput.setAttribute("title", message);
  }

  function clearPathError() {
    if (!pathError?.textContent) return;
    pathError.textContent = "";
    pathInput.removeAttribute("aria-invalid");
    pathInput.removeAttribute("title");
  }

  /** Open the typed path; the listing stays until it loads. */
  function goTyped() {
    const typed = pathInput.value.trim();
    if (!typed || typed === shown) return;
    return load(typed, undefined, { typed: true });
  }

  /** The toolbar's choose button; in the place picker its label and note follow the folder. */
  function chooseButton(current) {
    if (!placeMode) return button(chooseLabel, () => choose(current), null, "path-choose");
    const note = chooseNote(current);
    const action = el("button", { class: "btn btn-sm path-entry path-choose", type: "button", title: note }, typeof chooseLabel === "function" ? chooseLabel(current) : chooseLabel);
    action.addEventListener("click", async () => {
      if (action.disabled) return;
      action.disabled = true;
      status.textContent = "";
      status.classList.remove("is-error");
      try {
        await choose(current);
      } catch (error) {
        status.textContent = error.message;
        status.classList.add("is-error");
      } finally {
        action.disabled = false;
      }
    });
    return [note ? el("span", { class: "path-choose-note" }, note) : null, action];
  }

  async function load(path, fallback, { typed = false } = {}) {
    const run = ++generation;
    if (!typed) {
      if (!placeMode) location.textContent = "";
      status.textContent = "Loading…";
      entries.replaceChildren();
      if (panel.isConnected) panel.focus();
    }
    clearPathError();
    try {
      const data = await loader(path);
      if (run !== generation) return;
      const current = data.current || data.path;
      const items = data.entries || [...(data.directories || []), ...(data.files || [])];
      shown = current || "";
      if (placeMode) {
        pathInput.value = shown;
        pathInput.scrollLeft = pathInput.scrollWidth;
      } else {
        location.textContent = current ? pathLabel(current) : "";
        location.setAttribute("title", current || "");
      }
      status.classList.remove("is-error");
      status.textContent = items.length === 0 ? "This directory is empty." : (data.truncated ? "The list is truncated. Type a path to go further." : "");
      // Moving and choosing lead the list in a row of their own (laid out inline outside the chat's side panel).
      const tools = [
        placeMode && current ? button(startLabel, () => load(start), null, "path-nav") : null,
        data.parent ? button("Parent directory", () => load(data.parent), null, "path-nav") : null,
        directories && current ? chooseButton(current) : null,
      ].flat().filter(Boolean);
      const folders = items.filter((entry) => entry.is_dir || !directories).map((entry) => entry.is_dir
        ? button(entry.name, () => load(entry.path), "Directory", "path-dir")
        : button(entry.name, () => choose(entry.path), "File"));
      const controls = [...tools, ...folders];
      const actions = current && folderActions?.(current, (path) => {
        if (run === generation && panel.isConnected) return load(path);
      });
      entries.replaceChildren(...(tools.length ? [el("div", { class: "path-picker-tools" }, tools)] : []), ...folders,
        ...(actions ? [actions] : []));
      if (document.activeElement === panel) controls[0]?.focus();
    } catch (error) {
      if (run !== generation) return;
      if (typed) {
        showPathError(error.message);
        return;
      }
      if (fallback !== undefined && (error.status === 400 || error.status === 403)) {
        await load(fallback, fallback ? "" : undefined);
        return;
      }
      if (!recover) {
        status.textContent = error.message;
        return;
      }
      status.textContent = `Could not browse: ${error.message}`;
      const home = button(recover.label, () => load(recover.path));
      entries.replaceChildren(home);
      if (document.activeElement === panel) home.focus();
    }
  }

  browse.addEventListener("click", () => {
    if (!panel.hidden) {
      close();
      return;
    }
    panel.hidden = false;
    browse.setAttribute("aria-expanded", "true");
    if (popover) {
      document.addEventListener("pointerdown", onOutsidePress, true);
      document.addEventListener("keydown", onEscape, true);
    }
    if (placeMode || initialPath !== undefined) return load(initialPath ?? start);
    const typed = input.value.trim();
    const slash = typed.lastIndexOf("/");
    const parent = slash >= 0 ? typed.slice(0, slash) || "/" : "";
    const initial = directories || typed.endsWith("/") ? typed : parent;
    load(initial || start, initial && initial !== parent ? parent : "");
  });
  pathInput?.addEventListener("input", clearPathError);
  pathInput?.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    // The picker can sit inside a form (the chat composer): Enter opens the path, it never submits.
    event.preventDefault();
    event.stopPropagation?.();
    return goTyped();
  });
  panel.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
      browse.focus();
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    if (event.target?.tagName === "INPUT") return;
    event.stopPropagation?.();
    const buttons = [...entries.querySelectorAll("button")].filter((button) => !button.disabled && !button.closest?.("[hidden]"));
    const index = buttons.indexOf(document.activeElement);
    event.preventDefault();
    const next = event.key === "ArrowDown" ? index + 1 : (index < 0 ? buttons.length - 1 : index - 1);
    buttons[Math.max(0, Math.min(next, buttons.length - 1))]?.focus();
  });
  const root = el("div", { class: popover ? "path-picker path-picker-anchored" : "path-picker" },
    placeMode ? browse : el("div", { class: "inline-form" }, input, browse), panel);
  return root;
}

export function pathField(label, input, { wide = false, hint, ...pickerOptions } = {}) {
  if (!input.getAttribute("aria-label")) input.setAttribute("aria-label", label);
  return el("div", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label), pathPicker(input, pickerOptions), hint);
}
