import { selectInput, setSelectChoices } from "./form.js";

export function modelLabel(catalogModel) {
  if (catalogModel.label) return catalogModel.label;
  const ref = catalogModel.model_ref ?? "";
  const id = catalogModel.model ?? ref.slice(ref.indexOf("/") + 1);
  const claude = /^claude-(opus|sonnet|haiku)-(\d+)(?:-(\d+))?(?:-\d{8})?$/.exec(id);
  if (!claude) return catalogModel.model ?? catalogModel.model_ref;
  const [, family, major, minor] = claude;
  return `${family[0].toUpperCase()}${family.slice(1)} ${major}${minor ? `.${minor}` : ""}`;
}

export const providerLabel = (value) => value ? value[0].toUpperCase() + value.slice(1) : value;
export const effortLabel = (value) => value === "xhigh" ? "XHigh" : providerLabel(value);

export function modelWithEffortLabel(catalog, ref, effort) {
  return [modelLabel(findModel(catalog, ref) ?? { model_ref: ref }), effortLabel(effort)].filter(Boolean).join(" ");
}

export function findModel(catalog, ref) {
  return catalog?.models?.find((model) => model.model_ref === ref);
}

export function modelChoices(catalog) {
  return [
    ...(catalog?.models || []).map((model) => ({ value: model.model_ref, label: modelLabel(model) })),
    ...(catalog?.combos || []).map(({ name }) => ({ value: name, label: `${name} (combo)` })),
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
