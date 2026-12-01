// Form controls. Every control is a plain element (or `{ node, read }` when it is a group), wrapped by `field()`.

import { el } from "../core/dom.js";

export { pathField } from "./path-picker.js";

/** Route segment that opens the "create" form (`#/<page>/new`), so it cannot be used as a name. */
export const NEW = "new";

/** `label.field`: a small label above the control, with an optional hint underneath. */
export function field(label, control, { wide = false, hint = null } = {}) {
  return el("label", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label),
    control,
    hint);
}

/**
 * `div.field[role=group]` for a control made of several inputs (kvEditor, listEditor, …): a `<label>` may wrap only
 * one control, and buttons inside a label confuse its accessible name.
 */
export function fieldGroup(label, control, { wide = false, hint = null } = {}) {
  return el("div", { class: `field${wide ? " wide" : ""}`, role: "group", "aria-label": label },
    el("span", { class: "field-label" }, label),
    control,
    hint);
}

export function textInput(value, props = {}, { mono = true } = {}) {
  return el("input", {
    class: mono ? "input input-mono" : "input",
    type: "text",
    value: value ?? "",
    ...props,
  });
}

/**
 * `<select>` over `choices`: strings, or `{ value, label }` when the shown text differs from the stored value.
 * The current value is kept as an option even when it is not one of them.
 */
export function selectInput(value, choices, props = {}) {
  const items = [];
  for (const choice of choices) {
    const item = choice !== null && typeof choice === "object" ? choice : { value: choice };
    if (item.value === undefined || item.value === null || items.some((known) => known.value === String(item.value))) continue;
    items.push({ value: String(item.value), label: String(item.label ?? item.value) });
  }
  if (value !== undefined && value !== null && !items.some((item) => item.value === String(value))) {
    items.unshift({ value: String(value), label: String(value) });
  }
  const input = el("select", { class: "input", ...props }, items.map((item) => el("option", { value: item.value }, item.label)));
  input.value = value ?? items[0]?.value ?? "";
  return input;
}

/**
 * Write-only password input. It never gets a `value` attribute, so a stored secret cannot be reflected into the DOM;
 * read `.value` and clear it after saving.
 */
export function secretInput(props = {}) {
  return el("input", { class: "input input-mono", type: "password", autocomplete: "new-password", ...props });
}

export function textArea(value, props = {}, { mono = true } = {}) {
  const input = el("textarea", { class: mono ? "input input-mono textarea" : "input textarea", ...props });
  input.value = value ?? "";
  return input;
}

export function checkbox(checked = false, props = {}) {
  return el("input", { type: "checkbox", checked: Boolean(checked), ...props });
}

/** `label.check-row`: a checkbox (or radio) with its text and optional muted detail on the same line. */
export function checkRow(input, label, extra = null) {
  return el("label", { class: "check-row" }, input, el("span", { class: "check-label" }, label), extra);
}

/**
 * A boxed list of labelled checkboxes. Selected values that are not among `options` stay listed (after them) so they
 * can be unticked.
 * @param {object} options
 * @param {Array<string|{value: string, label?: string|Node, detail?: string|Node}>} options.options
 * @param {string[]} [options.value] the checked values
 * @param {boolean} [options.names] the labels are resource names (shown with the `item-name` weight)
 * @returns {{ node: HTMLElement, read: () => string[], boxes: Map<string, HTMLInputElement> }} `read()` keeps
 *   option order
 */
export function checkGroup({ options = [], value = [], names = false } = {}) {
  const selected = new Set(value || []);
  const items = new Map();
  for (const choice of [...options, ...selected]) {
    const item = choice !== null && typeof choice === "object" ? choice : { value: choice };
    if (!items.has(item.value)) items.set(item.value, item);
  }
  const boxes = new Map();
  const rows = [...items.values()].map((item) => {
    const box = checkbox(selected.has(item.value), { value: item.value });
    boxes.set(item.value, box);
    const text = item.label ?? item.value;
    return checkRow(box, names ? el("span", { class: "item-name" }, text) : text,
      item.detail ? el("span", { class: "muted small" }, item.detail) : null);
  });
  return {
    node: el("div", { class: "check-box" }, rows),
    read: () => [...boxes].filter(([, box]) => box.checked).map(([key]) => key),
    boxes,
  };
}

/**
 * A titled group of fields inside a form or peek (`.sub-section`): heading, optional one-line description, and
 * optional controls (a count, a button) on the right of the heading.
 * @param {object} options
 * @param {string} options.title
 * @param {string|Node|null} [options.description]
 * @param {Node|Node[]|null} [options.actions]
 * @param {Array<Node|null>|Node|null} [options.fields] the content, in order
 * @param {string|null} [options.ariaLabel] names the section (defaults to the title)
 */
export function formSection({ title, description = null, actions = null, fields = [], ariaLabel = null }) {
  const heading = description
    ? el("div", { class: "title-stack" }, el("h3", { class: "sub-title" }, title), el("p", { class: "hint" }, description))
    : el("h3", { class: "sub-title" }, title);
  const actionNodes = [actions].flat().filter((node) => node !== null && node !== undefined && node !== false);
  return el("section", { class: "sub-section", "aria-label": ariaLabel || title },
    actionNodes.length ? el("div", { class: "sub-head" }, heading, actionNodes) : heading,
    fields);
}

/**
 * A row of toggle buttons where exactly one is pressed (`.seg-group > .seg-btn[aria-pressed]`).
 * @param {object} options
 * @param {string} options.label accessible name of the group
 * @param {Array<{value: string, label: string}>} options.options
 * @param {string} options.value the pressed option
 * @param {(value: string) => void} options.onChange called after the pressed option changes
 * @returns {HTMLElement & { setValue: (value: string) => void }}
 */
export function segmentedControl({ label, options, value, onChange = () => {} }) {
  const buttons = options.map((option) => {
    const button = el("button", { type: "button", class: "seg-btn", "aria-pressed": "false" }, option.label);
    button.addEventListener("click", () => {
      if (current === option.value) return;
      group.setValue(option.value);
      onChange(option.value);
    });
    return [option.value, button];
  });
  let current = value;
  const group = el("div", { class: "seg-group", role: "group", "aria-label": label }, buttons.map(([, button]) => button));
  group.setValue = (next) => {
    current = next;
    for (const [key, button] of buttons) button.setAttribute("aria-pressed", key === next ? "true" : "false");
  };
  group.setValue(value);
  return group;
}

/** Trimmed resource name, or `{ error }`. `isNew` also reserves the "new" route segment. */
export function validateName(raw, isNew) {
  const name = String(raw || "").trim();
  if (!name) return { error: "Name is required." };
  if (name.includes("/")) return { error: "Name cannot contain \"/\"." };
  if (isNew && name === NEW) return { error: "\"new\" is reserved for this form. Choose another name." };
  return { name };
}
