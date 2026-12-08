import { fieldGroup, segmentedControl } from "../../components/form.js";
import { el } from "../../core/dom.js";

const hint = (text) => el("span", { class: "hint" }, text);
const inputChanged = (node) => node.dispatchEvent(new Event("input", { bubbles: true }));

/** Render the default and allowed effort fields and read their model override values. */
export function modelEffortFields(steps, value) {
  let effort = value.effort ?? "";
  const savedEffortUnavailable = effort !== "" && !steps.includes(effort);
  const defaultEffort = segmentedControl({
    label: "Default effort",
    options: [{ value: "", label: "Default" }, ...steps.map((step) => ({ value: step, label: step }))],
    value: effort,
    onChange: (next) => {
      effort = next;
      unavailableHint?.remove();
      inputChanged(defaultEffort);
    },
  });
  // Preserve a saved default that the current catalog doesn't offer until the user picks a replacement.
  const unavailableHint = savedEffortUnavailable ? hint(`Saved effort: ${effort} (currently unavailable).`) : null;
  const defaultField = el("div", { class: "field" },
    el("span", { class: "field-label" }, "Default effort"),
    defaultEffort, hint("Used when an alias or turn does not choose an effort."), unavailableHint);

  const selected = new Set(value.efforts?.length ? value.efforts : steps);
  const choices = [...new Set([...steps, ...selected])];
  const allowed = fieldGroup("Allowed efforts", el("div", { class: "chips" }, choices.map((step) => {
    const button = el("button", {
      class: "chip effort-chip", type: "button", "aria-pressed": String(selected.has(step)),
      onclick: () => {
        if (selected.has(step)) selected.delete(step);
        else selected.add(step);
        button.setAttribute("aria-pressed", String(selected.has(step)));
        inputChanged(button);
      },
    }, step);
    return button;
  })), {
    hint: hint(steps.length ? "Toggle off any effort to restrict the choices. An empty list uses the defaults." : "Choose the effort steps after the model is saved."),
  });
  return {
    fields: [defaultField, allowed],
    read: () => {
      const efforts = choices.filter((step) => selected.has(step));
      return { effort, efforts: efforts.length === steps.length && !value.efforts?.length ? [] : efforts };
    },
  };
}
