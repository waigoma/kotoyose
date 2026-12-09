export function findModel(catalog, ref) {
  return catalog?.models?.find((model) => model.model_ref === ref);
}

export function effortStepsFor(catalog, name) {
  const model = findModel(catalog, name);
  return model?.efforts ?? catalog?.effort_steps?.[model?.driver] ?? [];
}
