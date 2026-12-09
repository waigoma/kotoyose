import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { folderBrowser } from "./folder-browser.js";
import { openFolderDialog } from "./folder-dialog.js";

const browseServer = (path) => api.browse(path);
const recoverServer = { label: "Go to home directory", path: "~" };

function parentDirectory(path) {
  const separator = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const rootLength = path.startsWith("/") ? 1 : 3;
  return path.slice(0, Math.max(separator, rootLength));
}

/**
 * Wrap a path input with a Browse button. The explicit initialPath overrides the typed value.
 * Choosing writes the input and dispatches input and change unless the caller handles onChoose.
 * @param {HTMLInputElement} input
 * @param {object} [options] Folder browser options, plus title, where, browseWhere and buttonLabel.
 * @returns {HTMLElement}
 */
export function pathPicker(input, {
  directories = false, start = "", loader = browseServer, recover = recoverServer,
  title, where = title === undefined && loader === browseServer ? "on this machine" : null,
  browseWhere = "server paths",
  buttonLabel = "Browse…", initialPath, onChoose, ...options
} = {}) {
  const label = input.getAttribute("aria-label");
  const browse = el("button", {
    class: "btn btn-sm", type: "button", "aria-haspopup": "dialog", "aria-expanded": "false",
    "aria-label": label ? `Browse ${browseWhere} for ${label}` : null,
  }, buttonLabel);
  async function browseForPath() {
    if (browse.getAttribute("aria-expanded") === "true") return;
    const typed = input.value.trim();
    const absolute = typed.startsWith("/") || /^[A-Za-z]:[\\/]/.test(typed);
    const typedPath = absolute && !directories ? parentDirectory(typed) : typed;
    browse.focus();
    browse.setAttribute("aria-expanded", "true");
    try {
      const path = await openFolderDialog({
        ...options, title: title ?? (directories ? "Choose a folder" : "Choose a file"),
        where, directories, start, loader, recover,
        initialPath: initialPath ?? (absolute ? typedPath : undefined), onChoose,
      });
      if (path === null || onChoose) return;
      input.value = path;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    } finally {
      browse.setAttribute("aria-expanded", "false");
    }
  }
  browse.addEventListener("click", () => { void browseForPath(); });
  return el("div", { class: "path-picker" }, el("div", { class: "inline-form" }, input, browse));
}

/**
 * Browse a place's directories inline. The caller applies the choice in onChoose.
 * @returns {HTMLElement} The Browse button and its expandable folder browser.
 * @throws {TypeError} If onChoose is missing or is not a function.
 */
export function placePathPicker({
  onChoose, buttonLabel = "Browse…", browseWhere = "server paths", title = "Server file browser",
  loader = browseServer, recover = recoverServer, chooseLabel = "Choose this directory", ...options
} = {}) {
  if (typeof onChoose !== "function") throw new TypeError("placePathPicker requires onChoose to be a function");
  const browse = el("button", {
    class: "btn btn-sm", type: "button", "aria-expanded": "false", "aria-label": `Browse folders on ${browseWhere}`,
  }, buttonLabel);
  let browser;
  function close() {
    browser.node.remove();
    browser = null;
    browse.setAttribute("aria-expanded", "false");
  }

  browse.addEventListener("click", () => {
    if (browser) {
      close();
      return;
    }
    browser = folderBrowser({ ...options, loader, recover, chooseLabel, onChoose, directories: true });
    browser.node.setAttribute("aria-label", title);
    browser.node.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      browse.focus();
    });
    root.append(browser.node);
    browse.setAttribute("aria-expanded", "true");
    browser.focus();
  });
  const root = el("div", { class: "path-picker" }, browse);
  return root;
}

export function pathField(label, input, { wide = false, hint, ...pickerOptions } = {}) {
  if (!input.getAttribute("aria-label")) input.setAttribute("aria-label", label);
  return el("div", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label), pathPicker(input, pickerOptions), hint);
}
