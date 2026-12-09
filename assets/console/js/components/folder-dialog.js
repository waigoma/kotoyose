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
    browser.focus();
  });
}
