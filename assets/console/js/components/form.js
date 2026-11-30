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

/** `<select>` over `choices`; the current value is kept as an option even when it is not one of them. */
export function selectInput(value, choices, props = {}) {
  const values = [...new Set([value, ...choices].filter((item) => item !== undefined && item !== null))];
  const input = el("select", { class: "input", ...props }, values.map((item) => el("option", { value: item }, item)));
  input.value = value ?? values[0] ?? "";
  return input;
}

export function textArea(value, props = {}, { mono = true } = {}) {
  const input = el("textarea", { class: mono ? "input input-mono textarea" : "input textarea", ...props });
  input.value = value ?? "";
  return input;
}

export function checkbox(checked = false, props = {}) {
  return el("input", { type: "checkbox", checked: Boolean(checked), ...props });
}

/** One checkbox per name; names already selected but no longer defined stay listed so they can be unticked. */
export function referenceInput(value, names) {
  const selected = new Set(value || []);
  const controls = [...new Set([...selected, ...names])].map((name) => ({ name, input: checkbox(selected.has(name)) }));
  return {
    node: el("div", { class: "stack" }, controls.map(({ name, input }) => el("label", {}, input, " ", name))),
    read: () => controls.filter(({ input }) => input.checked).map(({ name }) => name),
  };
}

/** Trimmed resource name, or `{ error }`. `isNew` also reserves the "new" route segment. */
export function validateName(raw, isNew) {
  const name = String(raw || "").trim();
  if (!name) return { error: "Name is required." };
  if (name.includes("/")) return { error: "Name cannot contain \"/\"." };
  if (isNew && name === NEW) return { error: "\"new\" is reserved for this form. Choose another name." };
  return { name };
}
