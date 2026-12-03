import { selectInput, setSelectChoices } from "./form.js";

export function modelLabel(catalogModel) {
  return catalogModel.label || catalogModel.model_ref;
}

export function findModel(catalog, ref) {
  return catalog?.models?.find((model) => model.model_ref === ref);
}

export function modelChoices(catalog) {
  return [
    ...(catalog?.models || []).map((model) => ({ value: model.model_ref, label: modelLabel(model) })),
    ...(catalog?.combos || []).map(({ name }) => ({ value: name, label: name })),
  ];
}

export function modelEffortInput(catalog, modelInput, value) {
  const choices = () => {
    const model = findModel(catalog, modelInput.value);
    const steps = model?.efforts ?? catalog?.effort_steps?.[model?.driver] ?? [];
    return [{ value: "", label: "default" }, ...steps];
  };
  const effort = selectInput(value ?? "", choices(), { "aria-label": "Effort" });
  modelInput.addEventListener("change", () => {
    effort.value = "";
    setSelectChoices(effort, choices());
  });
  return effort;
}

export function splitCooldownKey(key) {
  const separator = key.indexOf("|");
  return separator < 0 ? ["", key] : [key.slice(0, separator), key.slice(separator + 1)];
}
