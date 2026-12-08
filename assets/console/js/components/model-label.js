import { providerName } from "./provider-names.js";
import { selectInput, setSelectChoices } from "./form.js";

// A release date in an id ("claude-opus-4-5-20251101") says nothing a label needs.
const DATE_TOKEN = /-\d{8}(?=-|$)/g;

/**
 * A model's name for people: its label, or one read from its id ("Opus 4.5" for claude-opus-4-5-20251101). The
 * server labels a dated id with the id itself, so that label counts as none. The id stays searchable in the pickers.
 */
export function modelLabel(catalogModel) {
  const ref = catalogModel.model_ref ?? "";
  const id = catalogModel.model ?? ref.slice(ref.indexOf("/") + 1);
  const { label } = catalogModel;
  if (label && !(label === id && id.match(DATE_TOKEN))) return label;
  const undated = id.replace(DATE_TOKEN, "");
  const claude = /^claude-(opus|sonnet|haiku|fable)-(\d+)(?:-(\d+))?$/.exec(undated);
  if (!claude) return (catalogModel.model ?? catalogModel.model_ref ?? "").replace(DATE_TOKEN, "");
  const [, family, major, minor] = claude;
  return `${family[0].toUpperCase()}${family.slice(1)} ${major}${minor ? `.${minor}` : ""}`;
}

const capitalized = (value) => value ? value[0].toUpperCase() + value.slice(1) : value;
export const providerLabel = (value) => providerName(value, { displayName: capitalized(value) }).product;
export const effortLabel = (value) => value === "xhigh" ? "XHigh" : capitalized(value);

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
