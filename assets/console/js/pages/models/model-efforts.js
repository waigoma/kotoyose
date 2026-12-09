import { segmentedControl } from "../../components/form.js";
import { el } from "../../core/dom.js";

const inputChanged = (node) => node.dispatchEvent(new Event("input", { bubbles: true }));

/** Render the default and allowed effort fields and read their model override values. */
export function modelEffortFields(steps, value, isNew) {
  let effort = value.effort ?? "";
  const savedEffortUnavailable = effort !== "" && !steps.includes(effort);
  const defaultEffort = segmentedControl({
    options: [{ value: "", label: "Default" }, ...steps.map((step) => ({ value: step, label: step }))],
    value: effort,
    onChange: (next) => {
      effort = next;
      unavailableHint?.remove();
      inputChanged(defaultEffort);
    },
  });
  // Keep a saved but unavailable default until the user replaces it with an offered choice.
  const unavailableHint = savedEffortUnavailable
    ? el("span", {}, el("br"), `Saved effort: ${effort} (currently unavailable).`) : null;
  const defaultHint = el("span", {}, "Used when an alias or turn does not choose an effort.",
    unavailableHint);

  const selected = new Set(value.efforts?.length ? value.efforts : steps);
  const choices = [...new Set([...steps, ...selected])];
  const allowed = el("div", { class: "chips", role: "group", "aria-label": "Allowed efforts" }, choices.map((step) => {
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
  }));
  const emptyHint = isNew ? "Choose the effort steps after the model is saved." : "The agent has not reported effort levels yet.";
  return {
    rows: [
      { label: "Default effort", control: el("div", { role: "group", "aria-label": "Default effort" }, defaultEffort), hint: defaultHint },
      { label: "Allowed efforts", control: allowed,
        hint: steps.length ? "Toggle off any effort to restrict the choices. An empty list uses the defaults." : emptyHint },
    ],
    read: () => {
      const efforts = choices.filter((step) => selected.has(step));
      return { effort, efforts: efforts.length === steps.length && !value.efforts?.length ? [] : efforts };
    },
  };
}
