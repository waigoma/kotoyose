import { el } from "../../core/dom.js";

export function createSidebarDrawer() {
  let sidebar;
  let search;
  let open = false;

  const toggle = el("button", {
    class: "btn btn-sm chat-drawer-toggle", type: "button",
    "aria-controls": "chat-sidebar", "aria-expanded": "false", "aria-label": "Toggle chats",
    onclick: () => open ? close() : setOpen(true),
  }, "Chats");
  const closeButton = el("button", {
    class: "btn btn-sm chat-drawer-toggle", type: "button", onclick: close,
  }, "Close chats");
  const backdrop = el("div", {
    class: "chat-drawer-backdrop", hidden: true, "aria-hidden": "true", onclick: close,
  });

  function setOpen(next) {
    open = next;
    if (open) sidebar.setAttribute("data-drawer-open", "");
    else sidebar.removeAttribute("data-drawer-open");
    backdrop.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    (open ? search : toggle).focus();
  }

  function close() {
    if (open) setOpen(false);
  }

  function escape(event) {
    if (event.key !== "Escape" || event.defaultPrevented || !open || event.target?.closest?.("dialog")) return;
    event.preventDefault();
    close();
  }

  function bind(node, input) {
    sidebar = node;
    search = input;
    document.addEventListener("keydown", escape);
  }

  return { toggle, closeButton, backdrop, close, bind, cleanup: () => document.removeEventListener("keydown", escape) };
}
