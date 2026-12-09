// Form controls. Every control is a plain element (or `{ node, read }` when it is a group), wrapped by `field()`.

import { el } from "../core/dom.js";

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
export function selectInput(value, choices, props = {}, { staleLabel = null } = {}) {
  const input = el("select", { class: "input", ...props });
  fillSelect(input, value, choices, staleLabel);
  return input;
}

/**
 * Replaces the choices of a `selectInput`, keeping its current value (as a stale option when no longer offered).
 * `staleLabel(value)` labels that stale option; it defaults to the value itself.
 */
export function setSelectChoices(input, choices, { staleLabel = null } = {}) {
  fillSelect(input, input.value, choices, staleLabel);
}

function fillSelect(input, value, choices, staleLabel = null) {
  const items = [];
  for (const choice of choices) {
    const item = choice !== null && typeof choice === "object" ? choice : { value: choice };
    if (item.value === undefined || item.value === null || items.some((known) => known.value === String(item.value))) continue;
    items.push({ value: String(item.value), label: String(item.label ?? item.value) });
  }
  if (value !== undefined && value !== null && !items.some((item) => item.value === String(value))) {
    items.unshift({ value: String(value), label: staleLabel ? staleLabel(String(value)) : String(value) });
  }
  input.replaceChildren(...items.map((item) => el("option", { value: item.value }, item.label)));
  input.value = value ?? items[0]?.value ?? "";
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
 * A check list whose ticked values have an order the user sets (prompts concatenated in order, fallback candidates).
 * Ticked values come first, in `value` order, each with ↑ / ↓; ticking another value appends it at the end, and
 * unticking returns it to the unticked rest (in option order). Ticked values that are not among `options` stay
 * listed so they can be unticked. Every change fires a bubbling `input` event on `node`.
 * @param {object} options
 * @param {Array<string|{value: string, label?: string|Node, detail?: string|Node}>} options.options
 * @param {string[]} [options.value] the ticked values, in order
 * @param {boolean} [options.names] the labels are resource names (shown with the `item-name` weight)
 * @param {boolean} [options.ranks] show the position ("#1") next to each ticked value
 * @param {string|null} [options.unusedText] shown next to each unticked value, e.g. "unused"
 * @returns {{ node: HTMLElement, read: () => string[] }} `read()` returns the ticked values in their order
 */
export function orderedCheckGroup({ options = [], value = [], names = false, ranks = false, unusedText = null } = {}) {
  const items = new Map();
  for (const choice of [...options, ...(value || [])]) {
    const item = choice !== null && typeof choice === "object" ? choice : { value: choice };
    if (!items.has(item.value)) items.set(item.value, item);
  }
  const optionOrder = [...items.keys()];
  const ticked = [...new Set(value || [])];
  const box = el("div", { class: "check-box ordered-check" });
  const changed = () => box.dispatchEvent(new Event("input", { bubbles: true }));
  const labelOf = (item) => {
    const text = item.label ?? item.value;
    return names ? el("span", { class: "item-name" }, text) : text;
  };
  const move = (index, offset) => {
    [ticked[index], ticked[index + offset]] = [ticked[index + offset], ticked[index]];
    render();
    changed();
  };
  const toggle = (key, on) => {
    const at = ticked.indexOf(key);
    if (on && at < 0) ticked.push(key);
    if (!on && at >= 0) ticked.splice(at, 1);
    render();
    changed();
  };
  function render() {
    const rows = ticked.map((key, index) => {
      const item = items.get(key);
      const input = checkbox(true, { value: key });
      input.addEventListener("change", () => toggle(key, input.checked));
      const name = String(item.value);
      return el("div", { class: "ordered-row" },
        checkRow(input, labelOf(item), item.detail ? el("span", { class: "muted small" }, item.detail) : null),
        el("span", { class: "ordered-moves" },
          ranks ? el("span", { class: "chip" }, `#${index + 1}`) : null,
          el("button", { class: "btn btn-sm", type: "button", disabled: index === 0, "aria-label": `Move ${name} up`,
            onclick: () => move(index, -1) }, "↑"),
          el("button", { class: "btn btn-sm", type: "button", disabled: index === ticked.length - 1,
            "aria-label": `Move ${name} down`, onclick: () => move(index, 1) }, "↓")));
    });
    const rest = optionOrder.filter((key) => !ticked.includes(key)).map((key) => {
      const item = items.get(key);
      const input = checkbox(false, { value: key });
      input.addEventListener("change", () => toggle(key, input.checked));
      return el("div", { class: "ordered-row" },
        checkRow(input, labelOf(item), item.detail ? el("span", { class: "muted small" }, item.detail) : null),
        unusedText ? el("span", { class: "ordered-moves hint" }, unusedText) : null);
    });
    box.replaceChildren(...rows, ...rest);
  }
  render();
  return { node: box, read: () => [...ticked] };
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
 * A row of toggle buttons (`.seg-group > .seg-btn[aria-pressed]`) where the matching option is pressed.
 * @param {object} options
 * @param {string} [options.label] accessible name of the group, omitted inside a labelled field group
 * @param {Array<{value: string, label: string, title?: string}>} options.options
 * @param {string} options.value the pressed option
 * @param {(value: string) => void} options.onChange called after the pressed option changes
 * @param {"sm"} [options.size] compact button sizing
 * @returns {HTMLElement & { setValue: (value: string) => void }}
 */
export function segmentedControl({ label, options, value, onChange = () => {}, size }) {
  const buttons = options.map((option) => {
    const button = el("button", { type: "button", class: "seg-btn", title: option.title, "aria-pressed": "false" }, option.label);
    button.addEventListener("click", () => {
      if (current === option.value) return;
      group.setValue(option.value);
      onChange(option.value);
    });
    return [option.value, button];
  });
  let current = value;
  const group = el("div", { class: size === "sm" ? "seg-group seg-sm" : "seg-group", role: label ? "group" : null, "aria-label": label }, buttons.map(([, button]) => button));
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
