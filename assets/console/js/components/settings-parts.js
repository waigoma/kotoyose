// Shared settings editor headers, property rows, pickers and editable item lists.

import { el } from "../core/dom.js";
import { distinctTags, groupByTag, tagColor, UNTAGGED } from "../core/tag-view.js";
import { confirmButton } from "./confirm.js";
import { textArea, textInput } from "./form.js";

/** Lay out the editor's identity and actions above its fields. */
export function editorHeader({ name, badge, description, tags, status, actions }) {
  return el("div", { class: "editor-header" },
    el("div", { class: "editor-name-row" }, name, badge, tags),
    el("div", { class: "editor-actions" }, actions),
    description, status);
}

/** A wrapping description editor whose line breaks from paste are stored as spaces. */
export function descriptionField(value) {
  const input = textArea(value, {
    class: "input textarea editor-description", rows: 1,
    "aria-label": "Description", placeholder: "Add a description…",
  }, { mono: false });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) event.preventDefault();
  });
  input.addEventListener("beforeinput", (event) => {
    if (event.inputType === "insertLineBreak" || event.inputType === "insertParagraph") event.preventDefault();
  });
  input.addEventListener("paste", (event) => {
    const text = event.clipboardData.getData("text/plain");
    const singleLine = text.replace(/\r\n|[\r\n\u2028\u2029]/g, " ");
    if (text === singleLine) return;
    event.preventDefault();
    input.setRangeText(singleLine, input.selectionStart, input.selectionEnd, "end");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  if (globalThis.CSS?.supports("field-sizing", "content") === false) {
    const fit = () => {
      const style = getComputedStyle(input);
      // "normal" line heights have no pixel value: fall back to 1.2 times the font size.
      const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.2;
      const maxHeight = 8 * lineHeight + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
      input.style.height = "0px";
      input.style.height = `${Math.min(input.scrollHeight, maxHeight)}px`;
    };
    input.addEventListener("input", fit);
    requestAnimationFrame(fit);
  }
  return input;
}

/** Pair labels and controls in a shared grid. Use setRowHidden(control, hidden) to toggle both cells. */
export function propertyRows(rows) {
  const cells = new Map();
  const grid = el("div", { class: "prop-rows" }, rows.map(({ label, control, hidden, hint }) => {
    const caption = el("div", { class: "prop-label", hidden }, label);
    const value = el("div", { class: "prop-value", hidden }, control,
      hint == null ? null : el("p", { class: "hint" }, hint));
    cells.set(control, [caption, value]);
    return [caption, value];
  }));
  grid.setRowHidden = (control, hidden) => {
    for (const cell of cells.get(control)) cell.hidden = hidden;
  };
  return grid;
}

const action = (label, props) => el("button", { type: "button", class: "btn btn-sm", ...props }, label);
const change = (node) => node.dispatchEvent(new Event("change", { bubbles: true }));

let closeCurrentMenu;

/** Mount above scrolling editor panes and release listeners when the anchor leaves the page. */
function openMenu(anchor, node, focus, onClose) {
  closeCurrentMenu?.();
  const doc = document;
  const view = window;
  const position = () => {
    const rect = anchor.getBoundingClientRect?.();
    if (!rect) return;
    const viewport = doc.documentElement;
    const margin = 8;
    const above = rect.top - margin;
    const below = viewport.clientHeight - rect.bottom - margin;
    const flip = node.scrollHeight > below && above > below;
    node.style.maxHeight = `${Math.max(0, flip ? above : below)}px`;
    const rightLimit = viewport.clientWidth - node.getBoundingClientRect().width - margin;
    node.style.left = `${Math.max(margin, Math.min(rect.left, rightLimit))}px`;
    node.style.top = `${flip ? rect.top - node.offsetHeight : rect.bottom}px`;
  };
  const outside = (event) => {
    if (node.contains(event.target) || anchor.contains(event.target)) return;
    const active = doc.activeElement;
    close({ restoreFocus: !active || active === doc.body || node.contains(active) });
  };
  const escape = (event) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    close();
  };
  const observer = typeof MutationObserver === "function" ? new MutationObserver(() => {
    if (!anchor.isConnected) close();
  }) : null;
  function close({ restoreFocus = true } = {}) {
    if (closeCurrentMenu !== close) return;
    closeCurrentMenu = null;
    observer?.disconnect();
    doc.removeEventListener("click", outside);
    doc.removeEventListener("keydown", escape, true);
    view.removeEventListener?.("resize", position);
    view.removeEventListener?.("scroll", position, true);
    node.removeEventListener("keydown", escape);
    node.remove();
    anchor.setAttribute("aria-expanded", "false");
    if (restoreFocus && anchor.isConnected) anchor.focus({ preventScroll: true });
    onClose?.();
  }
  closeCurrentMenu = close;
  doc.body.append(node);
  observer?.observe(doc.body, { childList: true, subtree: true });
  doc.addEventListener("click", outside);
  doc.addEventListener("keydown", escape, true);
  view.addEventListener?.("resize", position);
  view.addEventListener?.("scroll", position, true);
  node.addEventListener("keydown", escape);
  position();
  anchor.setAttribute("aria-expanded", "true");
  focus?.focus({ preventScroll: true });
  return { node, close, position };
}

function optionGroups(matches, tags, tagged) {
  if (tagged) return groupByTag(matches.map(({ value }) => value), tags);
  const groups = new Map();
  for (const { value, group: name } of matches) {
    const group = name || null;
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push(value);
  }
  if (groups.has(null)) {
    const ungrouped = groups.get(null);
    groups.delete(null);
    groups.set(null, ungrouped);
  }
  return [...groups].map(([group, names]) => ({ group, names }));
}

/** Open a searchable picker. Options may use named groups or colored tags. Multi-select keeps the menu open. */
export function searchMenu({ anchor, options, selected = [], multiple = false, onPick, onClose }) {
  const chosen = new Set(selected);
  const input = textInput("", { placeholder: "Search…", "aria-label": "Search options" }, { mono: false });
  const results = el("div");
  const node = el("div", { class: "search-menu search-menu--picker", role: "group", "aria-label": "Options" }, input, results);
  const byValue = new Map(options.map((option) => [option.value, option]));
  const tags = Object.fromEntries(options.map(({ value, tag }) => [value, tag ? [tag] : []]));
  const tagged = distinctTags(tags).length > 0;
  let buttons = [];
  let menu;
  const render = () => {
    const query = input.value.trim().toLowerCase();
    const matches = [...byValue.values()].filter(({ label, description, group }) =>
      [label, description, group].some((text) => text?.toLowerCase().includes(query)));
    buttons = [];
    const sections = optionGroups(matches, tags, tagged).map(({ tag, group, names }, index, groups) => {
      const entries = names.map((value) => {
        const { label, description } = byValue.get(value);
        const picked = chosen.has(value);
        const check = el("span", { "aria-hidden": "true", hidden: !picked }, "✓");
        const button = action([
          el("span", {}, label),
          description ? el("span", { class: "settings-item-description" }, description) : null,
          check,
        ], {
          class: "btn search-option",
          "aria-pressed": String(picked),
          onclick: () => {
            onPick(value);
            if (!multiple) return menu.close();
            const wasPicked = chosen.delete(value);
            if (!wasPicked) chosen.add(value);
            check.hidden = wasPicked;
            button.classList.toggle("is-selected", !wasPicked);
            button.setAttribute("aria-pressed", String(!wasPicked));
          },
        });
        button.classList.toggle("is-selected", picked);
        buttons.push(button);
        return button;
      });
      if (!tag && !group) {
        return el("div", { class: groups.length > 1 ? "search-menu-ungrouped" : null }, entries);
      }
      const id = `search-menu-heading-${index}`;
      const palette = tag ? tagColor(tag) : null;
      const heading = el("div", {
        id, class: "search-menu-group",
        style: palette ? `--tag-bg:${palette.bg};--tag-fg:${palette.fg}` : null,
      }, tag ? `# ${tag === UNTAGGED ? "untagged" : tag}` : group);
      return el("div", { role: "group", "aria-labelledby": id }, heading, entries);
    });
    results.replaceChildren(...(buttons.length ? sections : [el("p", { class: "hint" }, "No matches.")]));
    menu?.position();
  };
  input.addEventListener("input", render);
  node.addEventListener("keydown", (event) => {
    const index = buttons.indexOf(document.activeElement);
    if (event.key === "Enter" && index === -1) {
      event.preventDefault();
      buttons[0]?.click();
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const next = event.key === "ArrowDown" ? index + 1 : (index < 0 ? buttons.length - 1 : index - 1);
    const target = buttons[next] ?? input;
    target.focus({ preventScroll: true });
    target.scrollIntoView?.({ block: "nearest" });
  });
  render();
  menu = openMenu(anchor, node, input, onClose);
  return { node, close: menu.close };
}

/**
 * Return a picker whose value preserves null. Use setValue to refresh the
 * display silently. A different user pick calls onChange and emits a bubbling change event.
 */
export function pickerButton({ label, value, options, onChange, render }) {
  let menu;
  const button = action(null, {
    class: "btn picker-button", "aria-label": label, "aria-expanded": "false",
    onclick: () => {
      if (menu) return menu.close();
      menu = searchMenu({
        anchor: button, options, selected: [button.value], onClose: () => { menu = null; },
        onPick: (next) => {
          if (next === button.value) return;
          button.setValue(next);
          onChange(next);
          change(button);
        },
      });
    },
  });
  Object.defineProperty(button, "value", {
    get: () => value,
    set: (next) => { value = next; },
  });
  button.setValue = (next) => {
    button.value = next;
    const option = options.find((entry) => entry.value === next);
    button.setAttribute("title", option?.group ? `${option.label} · ${option.group}` : (option?.label ?? next ?? ""));
    if (option?.group) button.setAttribute("aria-description", `${option.label}, ${option.group}`);
    else button.removeAttribute("aria-description");
    button.replaceChildren(el("span", { class: "picker-button-label" }, (option && render?.(option)) ?? option?.label ?? next),
      el("span", { "aria-hidden": "true" }, "▾"));
  };
  button.setValue(value);
  return button;
}

/** Edit an ordered snapshot of item names and emit a bubbling change on each edit. */
export function itemList({
  title, unit, units = `${unit}s`, items, options, describe, ordered = false, note = null, menuMode = "toggle",
}) {
  const values = [...items];
  const count = title ? el("span", { class: "hint" }) : null;
  const rows = el("div", { class: "item-list" });
  const remaining = () => options.filter(({ value }) => !values.includes(value));
  let menu;
  const add = action(`+ Add ${unit}`, {
    class: "item-list-add",
    "aria-expanded": "false",
    onclick: () => {
      if (menu) return menu.close();
      let lastRemove;
      menu = searchMenu({
        anchor: add, options: menuMode === "add" ? remaining() : options,
        selected: values, multiple: menuMode === "toggle",
        onClose: () => {
          menu = null;
          if (add.disabled) lastRemove?.focus();
        },
        onPick: (value) => {
          const index = values.indexOf(value);
          if (index < 0) values.push(value);
          else values.splice(index, 1);
          lastRemove = edited().at(-1)?.remove;
        },
      });
    },
  });
  const node = el(title ? "section" : "div", { class: title ? "sub-section" : null },
    title ? el("div", { class: "sub-head" }, el("h3", { class: "sub-title" }, title), count) : null,
    note ? el("p", { class: "hint" }, note) : null, rows, add);
  const details = new Map(options.map(({ value, description }) => [value, description]));
  const move = (index, offset, direction) => {
    const next = index + offset;
    if (next < 0 || next >= values.length) return;
    [values[index], values[next]] = [values[next], values[index]];
    edited().at(next)[direction].focus();
  };
  function renderRows() {
    if (count) count.textContent = `${values.length} ${values.length === 1 ? unit : units}`;
    if (menuMode === "add") add.disabled = remaining().length === 0;
    const controls = values.map((name, index) => {
      const description = describe?.(name) ?? details.get(name);
      const up = ordered ? action("↑", { disabled: index === 0, "aria-label": `Move ${name} up`,
        onclick: () => move(index, -1, index === 1 ? "down" : "up") }) : null;
      const down = ordered ? action("↓", { disabled: index === values.length - 1, "aria-label": `Move ${name} down`,
        onclick: () => move(index, 1, index === values.length - 2 ? "up" : "down") }) : null;
      const remove = action("✕", { "aria-label": `Remove ${name}`, onclick: () => {
        values.splice(index, 1);
        const next = edited();
        (next[index]?.remove ?? next.at(-1)?.remove ?? add).focus();
      } });
      const row = el("div", { class: "settings-item-row" },
        el("div", {}, el("span", { class: "mono" }, name),
          description ? el("div", { class: "settings-item-description" }, description) : null),
        el("div", { class: "settings-item-actions" }, up, down, remove));
      return { row, up, down, remove };
    });
    rows.replaceChildren(...controls.map(({ row }) => row));
    return controls;
  }
  function edited() {
    const controls = renderRows();
    change(node);
    return controls;
  }
  renderRows();
  return { node, read: () => [...values] };
}

/** Open editor actions, using the existing two-click confirmation for destructive items. */
export function moreMenu(items) {
  let menu;
  const trigger = action("⋯", { class: "btn btn-icon", "aria-label": "More actions", "aria-expanded": "false", onclick: () => {
    if (menu) return menu.close();
    const status = el("p", { class: "hint", role: "status" });
    const buttons = items.map(({ label, onSelect, danger, confirmLabel, setBusy, onStatus, disabled }) => {
      const onConfirm = async () => {
        const active = document.activeElement;
        const opened = menu;
        await onSelect();
        opened?.close({ restoreFocus: document.activeElement === active });
      };
      if (danger || confirmLabel) {
        return confirmButton({ label, confirmLabel, onConfirm, setBusy, onStatus, status,
          className: danger ? "btn btn-quiet-danger search-option" : "btn search-option" });
      }
      return action(label, { class: "btn search-option", disabled: disabled?.(), onclick: async () => {
        try {
          await onConfirm();
        } catch (error) {
          status.textContent = error.message;
        }
      } });
    });
    const popup = el("div", { class: "search-menu", role: "group", "aria-label": "More actions" }, buttons, status);
    menu = openMenu(trigger, popup, buttons.find((button) => !button.disabled), () => { menu = null; });
  } });
  return el("span", {}, trigger);
}
