import { el } from "../../core/dom.js";

export function mountHeaderMenu({ onRename, onDelete }) {
  const trigger = el("button", {
    class: "btn btn-sm", type: "button", "aria-label": "Conversation actions",
    "aria-haspopup": "menu", "aria-expanded": "false",
  }, "⋯");
  const menu = el("div", { class: "chat-header-menu-items", role: "menu", "aria-label": "Conversation actions", hidden: true });
  const node = el("div", { class: "chat-header-menu", hidden: true }, trigger, menu);
  let moveHandler = null;

  function close(restoreFocus = false) {
    menu.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    document.removeEventListener("pointerdown", outside, true);
    if (restoreFocus) trigger.focus();
  }

  function outside(event) {
    if (!node.contains(event.target)) close();
  }

  function item(label, action) {
    return el("button", {
      type: "button", role: "menuitem", tabindex: "-1", class: "chat-selection-option",
      onclick: () => {
        if (!action) return;
        close(true);
        return action();
      },
    }, label);
  }

  function open(index) {
    const move = item("Move to project", moveHandler);
    if (!moveHandler) {
      move.setAttribute("aria-disabled", "true");
      move.setAttribute("title", "Project moves are unavailable");
    }
    menu.replaceChildren(item("Rename", onRename), move, item("Delete", onDelete));
    menu.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    document.addEventListener("pointerdown", outside, true);
    Array.from(menu.querySelectorAll("button")).at(index).focus();
  }

  trigger.addEventListener("click", () => menu.hidden ? open(0) : close(true));
  trigger.addEventListener("keydown", (event) => {
    if (!["ArrowDown", "ArrowUp"].includes(event.key)) return;
    event.preventDefault();
    open(event.key === "ArrowDown" ? 0 : -1);
  });

  menu.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (event.key === "Tab") {
      close(true);
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const items = Array.from(menu.querySelectorAll("button"));
    const index = items.indexOf(document.activeElement);
    const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
      : (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[next].focus();
  });
  node.addEventListener("focusout", (event) => {
    if (event.relatedTarget && !node.contains(event.relatedTarget)) close();
  });

  return {
    node, close,
    setBusy(busy) { trigger.disabled = busy; },
    registerMoveHandler(handler) {
      close();
      moveHandler = handler;
    },
  };
}
