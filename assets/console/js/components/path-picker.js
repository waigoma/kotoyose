import { api } from "../core/api.js";
import { el } from "../core/dom.js";

/**
 * @param {HTMLInputElement} input
 * @param {object} [options]
 * @param {boolean} [options.directories] choose directories (and show only them) rather than files
 * @param {string} [options.start] the path listed when the input is empty
 * @param {(path: string) => Promise<object>} [options.loader] lists one path as `{ current, parent, entries }` (or
 *   `directories` / `files`; `truncated` adds a note). Defaults to the host's file browser.
 * @param {{ label: string, path: string }|null} [options.recover] the recovery button, or null to show the error alone
 * @param {(path: string) => unknown} [options.onChoose] handle selection outside the picker
 * @param {string} [options.chooseLabel] label for selecting the current directory
 * @param {(path: string, reload: (path: string) => Promise<void>|undefined) => HTMLElement} [options.folderActions]
 *   controls for the current directory; reload applies only while that listing is current
 * @param {string} [options.title] the panel's accessible name, which says whose folders it lists
 * @param {string} [options.browseWhere] where the folders are, for the button's name: "Browse <browseWhere> for <label>"
 * @param {string} [options.startLabel] the place picker's button back to its first listing ("Roots" by default)
 * @param {(path: string) => string} [options.pathLabel] how the current folder is written above the list (in full by
 *   default; the full path stays in its title)
 */
export function pathPicker(input, options) {
  return createPathPicker(input, { ...options, mode: "input" });
}

/**
 * Browse a place's directories without binding the selection to an input.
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
  onChoose = null, chooseLabel = "Choose this directory", mode = "input", folderActions = null,
  recover = { label: "Go to home directory", path: "~" }, title = "Server file browser", browseWhere = "server paths", buttonLabel = "Browse…", startLabel = "Roots",
  pathLabel = (path) => path,
} = {}) {
  const label = input?.getAttribute("aria-label");
  const browse = el("button", {
    class: "btn btn-sm", type: "button", "aria-expanded": "false",
    "aria-label": mode === "place" ? `Browse folders on ${browseWhere}`
      : label ? `Browse ${browseWhere} for ${label}` : null,
  }, buttonLabel);
  const location = el("p", { class: "file-path mono", "aria-label": mode === "place" ? "Current folder" : null });
  const status = el("p", { class: "hint", role: "status" });
  const entries = el("div", { class: "path-picker-entries" });
  const panel = el("section", {
    class: "card card-body stack path-picker-panel", hidden: true,
    "aria-label": title, tabindex: "-1",
  }, location, status, entries);

  let generation = 0;
  function close() {
    generation++;
    panel.hidden = true;
    browse.setAttribute("aria-expanded", "false");
  }

  function choose(path) {
    if (onChoose) return onChoose(path);
    input.value = path;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
    close();
    input.focus();
  }

  function button(label, action, kind, role = null) {
    return el("button", { class: role ? `btn btn-sm path-entry ${role}` : "btn btn-sm path-entry", type: "button", onclick: action },
      label, kind ? el("span", { class: "place-tag" }, kind) : null);
  }

  async function load(path, fallback) {
    const run = ++generation;
    location.textContent = "";
    status.textContent = "Loading…";
    entries.replaceChildren();
    if (panel.isConnected) panel.focus();
    try {
      const data = await loader(path);
      if (run !== generation) return;
      const current = data.current || data.path;
      const items = data.entries || [...(data.directories || []), ...(data.files || [])];
      location.textContent = current ? pathLabel(current) : "";
      location.setAttribute("title", current || "");
      status.textContent = items.length === 0 ? "This directory is empty." : (data.truncated ? "The list is truncated. Type a path to go further." : "");
      // Moving and choosing lead the list in a row of their own (laid out inline outside the chat's side panel).
      const tools = [
        mode === "place" && current ? button(startLabel, () => load(start), null, "path-nav") : null,
        data.parent ? button("Parent directory", () => load(data.parent), null, "path-nav") : null,
        directories && current ? button(chooseLabel, () => choose(current), null, "path-choose") : null,
      ].filter(Boolean);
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
    if (mode === "place") return load(start);
    const typed = input.value.trim();
    const slash = typed.lastIndexOf("/");
    const parent = slash >= 0 ? typed.slice(0, slash) || "/" : "";
    const initial = directories || typed.endsWith("/") ? typed : parent;
    load(initial || start, initial && initial !== parent ? parent : "");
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
  return el("div", { class: "path-picker" },
    mode === "place" ? browse : el("div", { class: "inline-form" }, input, browse), panel);
}

export function pathField(label, input, { wide = false, hint, ...pickerOptions } = {}) {
  if (!input.getAttribute("aria-label")) input.setAttribute("aria-label", label);
  return el("div", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label), pathPicker(input, pickerOptions), hint);
}
