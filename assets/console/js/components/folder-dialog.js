import { el } from "../core/dom.js";
import { folderBrowser } from "./folder-browser.js";

/**
 * Open a modal folder browser and resolve with the chosen path or null on dismissal.
 * `newFolder` follows the folder browser's folderActions contract and renders in the footer.
 * @returns {Promise<string|null>}
 */
export function openFolderDialog({
  title = "Choose a folder", where = null, newFolder = null, ...folderBrowserOptions
}) {
  const opener = document.activeElement;
  return new Promise((resolve) => {
    function finish(path) {
      dialog.remove();
      if (opener?.isConnected) opener.focus();
      resolve(path);
    }
    const dismiss = () => finish(null);
    const browser = folderBrowser({
      ...folderBrowserOptions,
      folderActions: newFolder ?? folderBrowserOptions.folderActions,
      onChoose: async (path) => {
        await folderBrowserOptions.onChoose?.(path);
        if (dialog.isConnected) finish(path);
      },
    });
    const choice = browser.node.querySelector("footer");
    choice.querySelector("button").classList.add("btn-primary");
    const dialog = el("dialog", { class: "folder-dialog", "aria-modal": "true", "aria-label": title },
      el("header", { class: "folder-dialog-head" },
        el("h2", { class: "card-title" }, title),
        where ? el("span", { class: "hint" }, where) : null,
        el("button", { class: "btn btn-sm", type: "button", "aria-label": "Close", onclick: dismiss }, "✕")),
      browser.node,
      el("div", { class: "folder-dialog-foot" },
        browser.node.querySelector("aside"),
        el("button", { class: "btn", type: "button", onclick: dismiss }, "Cancel"),
        choice));
    dialog.addEventListener("keydown", (event) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      if (event.isComposing) return;
      event.preventDefault();
      dismiss();
    });
    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      dismiss();
    });
    dialog.addEventListener("close", dismiss);
    document.body.append(dialog);
    if (dialog.showModal) dialog.showModal();
    else dialog.setAttribute("open", "");
    // A touch screen raises the keyboard on the path field, so only a fine pointer starts there.
    const fine = globalThis.matchMedia?.("(pointer: fine)")?.matches ?? true;
    if (fine) browser.focus();
    else browser.node.focus();
  });
}

function parentDirectory(path) {
  const separator = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const rootLength = path.startsWith("/") ? 1 : 3;
  return path.slice(0, Math.max(separator, rootLength));
}

/**
 * Wrap an input with a Browse button and return both the wrapper and the button.
 * A typed absolute local path seeds the dialog unless initialPath is supplied.
 * Choosing fires input and change unless onChoose handles the choice.
 * @returns {{ node: HTMLElement, button: HTMLButtonElement }}
 */
export function folderDialogButton(input, {
  directories = true, title, initialPath, onChoose, accessibleLabel, buttonLabel = "Browse…", ...options
}) {
  const browse = el("button", {
    class: "btn btn-sm", type: "button", "aria-haspopup": "dialog", "aria-expanded": "false",
    "aria-label": accessibleLabel,
  }, buttonLabel);

  async function browseForPath() {
    if (browse.disabled || browse.getAttribute("aria-expanded") === "true") return;
    const typed = input.value.trim();
    const absolute = /^(?:\/(?!\/)|[A-Za-z]:[\\/])/.test(typed);
    const typedPath = directories ? typed : parentDirectory(typed);
    browse.focus();
    browse.setAttribute("aria-expanded", "true");
    try {
      const path = await openFolderDialog({
        ...options, title: title ?? (directories ? "Choose a folder" : "Choose a file"), directories,
        initialPath: initialPath ?? (absolute ? typedPath : undefined), onChoose,
      });
      if (path === null || onChoose || browse.disabled || !input.isConnected) return;
      input.value = path;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    } finally {
      browse.setAttribute("aria-expanded", "false");
    }
  }

  browse.addEventListener("click", () => { void browseForPath(); });
  return {
    node: el("div", { class: "path-picker" }, el("div", { class: "inline-form" }, input, browse)),
    button: browse,
  };
}
