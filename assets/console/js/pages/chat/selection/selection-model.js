import { groupByTag } from "../../../core/tag-view.js";
import { effortLabel, findModel, modelLabel } from "../../../components/model-label.js";

export const SELECTION_MODE = Object.freeze({ COMPOSE: "compose", ALIAS: "alias" });
const byName = (list, name) => list?.find((item) => item.name === name);
const combo = (catalog, name) => byName(catalog?.combos, name);
const known = (catalog, name) => findModel(catalog, name) || combo(catalog, name);
const usable = (model, place) => Boolean(model?.places?.[place]?.connection);
const firstPlace = (catalog) => catalog?.places?.[0]?.name ?? null;
export { providerLabel } from "../../../components/model-label.js";

export function lastCompletedTurnModel(turns) {
  return turns?.findLast((turn) => ["completed", "done_unread"].includes(turn.status?.trim().toLowerCase()) && turn.model)?.model ?? null;
}

export function effortStepsFor(catalog, name) {
  const model = findModel(catalog, name);
  return model?.efforts ?? catalog?.effort_steps?.[model?.driver] ?? [];
}

function compose(catalog, fields) {
  const toolset = fields.toolset ?? null;
  return {
    mode: SELECTION_MODE.COMPOSE, alias: null, model: fields.model ?? null,
    effort: effortStepsFor(catalog, fields.model).includes(fields.effort) ? fields.effort : null,
    toolset, place: fields.place ?? firstPlace(catalog), folder: fields.cwd ?? fields.folder ?? null,
    approval: fields.approval ?? byName(catalog?.toolsets, toolset)?.approval ?? catalog?.default_preset ?? null,
    project: fields.project ?? null,
  };
}

export function chooseAlias(sel, catalog, name) {
  const alias = byName(catalog.aliases, name);
  if (!alias) return sel;
  const parts = alias.compose ?? {};
  const place = parts.place ?? alias.place ?? byName(catalog.places, alias.placement)?.name ?? null;
  return {
    ...compose(catalog, {
      ...parts, model: parts.model ?? alias.model_ref ?? alias.combo,
      place,
      approval: parts.approval ?? alias.approval_preset,
      project: sel.project,
      folder: !place || place === sel.place ? sel.folder : null,
    }),
    place,
    alias: name, mode: SELECTION_MODE.ALIAS,
  };
}

export function initialSelection({ catalog, sessionSettings: settings, project, lastCompletedModel, turns, preferred } = {}) {
  const projectName = settings?.project ?? project?.name ?? null;
  const preferredModel = findModel(catalog, preferred);
  const preferredPlace = catalog?.places?.find(({ name }) => usable(preferredModel, name))?.name;
  const place = settings?.place ?? project?.place
    ?? (!settings?.model && !project?.model ? preferredPlace : null) ?? firstPlace(catalog);
  const fallback = catalog?.models?.find((model) => usable(model, place))?.model_ref
    ?? catalog?.combos?.[0]?.name;
  const saved = settings?.alias ?? (!settings?.model && !project?.model
    ? [lastCompletedModel ?? lastCompletedTurnModel(turns), preferred].find((name) => byName(catalog?.aliases, name))
    : null);
  const fields = { ...project, ...settings, place, project: projectName };
  if (byName(catalog?.aliases, saved)) {
    const selection = chooseAlias(compose(catalog, fields), catalog, saved);
    return { ...selection, folder: fields.cwd ?? fields.folder ?? selection.folder, approval: fields.approval ?? selection.approval };
  }
  const model = [settings?.model, project?.model, preferred].find((name) => known(catalog, name)) ?? fallback;
  if (!model && catalog?.aliases?.length) return chooseAlias(compose(catalog, fields), catalog, catalog.aliases[0].name);
  return compose(catalog, {
    ...fields, model,
    effort: settings?.model === model ? settings?.reasoning_effort ?? settings?.effort : project?.effort,
  });
}

function edit(sel, fields) {
  if (Object.entries(fields).every(([key, value]) => sel[key] === value)) return sel;
  return { ...sel, ...fields, mode: SELECTION_MODE.COMPOSE };
}

const supportedEffort = (catalog, model, effort) => effortStepsFor(catalog, model).includes(effort) ? effort : null;

/** Select a model; a different model starts from `remembered` (its last effort), or Default when that is no longer offered. */
export function chooseModel(sel, catalog, model, remembered = null) {
  if (!known(catalog, model)) return sel;
  return edit(sel, {
    model, place: sel.place ?? firstPlace(catalog),
    effort: model === sel.model ? sel.effort : supportedEffort(catalog, model, remembered),
  });
}

/** Select a model together with one of its efforts (null is Default). */
export function chooseModelEffort(sel, catalog, model, effort) {
  if (!known(catalog, model)) return sel;
  return edit(sel, { model, place: sel.place ?? firstPlace(catalog), effort: supportedEffort(catalog, model, effort) });
}

export const chooseEffort = (sel, catalog, effort) => edit(sel, { effort: supportedEffort(catalog, sel.model, effort) });
export const chooseFolder = (sel, _catalog, folder) => ({ ...sel, folder: folder?.trim() || null });
export const chooseApproval = (sel, _catalog, approval) => edit(sel, { approval });
export const chooseToolset = (sel, _catalog, toolset) => edit(sel, { toolset });
export const clearAlias = (sel) => ({ ...sel, alias: null, mode: SELECTION_MODE.COMPOSE });

export function choosePlace(sel, catalog, place) {
  if (sel.place === place) return sel;
  const model = combo(catalog, sel.model) || usable(findModel(catalog, sel.model), place)
    ? sel.model : catalog.models?.find((item) => usable(item, place))?.model_ref ?? null;
  return edit(sel, { place, folder: null, model, effort: model === sel.model ? sel.effort : null });
}

export function modelGroups(catalog, place) {
  const groups = new Map();
  for (const model of catalog.models ?? []) {
    const provider = model.provider;
    if (!groups.has(provider)) groups.set(provider, []);
    groups.get(provider).push({
      name: model.model_ref, label: modelLabel(model),
      disabled: Boolean(place && !usable(model, place)), reason: model.places?.[place]?.error,
    });
  }
  if (catalog.combos?.length) groups.set("Combos", catalog.combos.map(({ name }) => ({ name, label: name })));
  return Array.from(groups, ([provider, models]) => ({ provider, models }));
}

export function savedGroups(catalog, tagsResponse) {
  const aliases = catalog.aliases ?? [];
  const tags = Object.fromEntries(aliases.map(({ name, tags }) => [name, tags ?? tagsResponse?.tags?.alias?.[name]]));
  return groupByTag(aliases.map(({ name }) => name), tags).map(({ tag, names }) => ({
    tag: tag === "Untagged" ? "No tag" : tag, items: names.map((name) => ({ name })),
  }));
}

export function validateSelection(sel, catalog) {
  if (sel?.mode === SELECTION_MODE.ALIAS) return byName(catalog?.aliases, sel.alias) ? [] : ["Choose a model"];
  if (!known(catalog, sel?.model)) return ["Choose a model"];
  if (!sel.place) return ["Choose a place"];
  const model = findModel(catalog, sel.model);
  if (model && !usable(model, sel.place)) return [model.places?.[sel.place]?.error ?? "Choose a model"];
  return [];
}

export function requestFields(sel) {
  const { approval, project, alias, model, toolset, place, folder, effort } = sel ?? {};
  if (sel?.mode === SELECTION_MODE.ALIAS) return { model: alias ?? "", selection: { approval, project }, cwd: folder };
  if (!model) return { model: "", selection: { approval, project }, cwd: folder };
  const selectedEffort = model.includes("/") ? effort : null;
  return {
    model: model && place ? `adhoc:${model}/${toolset || "-"}/${place}${selectedEffort ? `@${selectedEffort}` : ""}` : "",
    selection: { model, toolset, place, approval, project, ...(selectedEffort ? { effort: selectedEffort } : {}) },
    cwd: folder,
  };
}

export function runTargetForModel(model, catalog) {
  if (!model) return null;
  if (model.startsWith("adhoc:")) {
    const parts = model.slice(6).split("/");
    const place = parts.pop()?.split("@")[0];
    parts.pop();
    return { mode: SELECTION_MODE.COMPOSE, name: parts.join("/"), place };
  }
  return { mode: SELECTION_MODE.ALIAS, name: model, place: byName(catalog?.aliases, model)?.place ?? null };
}

const APPROVAL_NAMES = {
  "read-only": "Read only", "ask-all": "Ask all", "edit-auto": "Auto edit",
  "edit-auto-ask": "Auto edit, ask", full: "Full",
};

export function chipLabels(sel, catalog) {
  const model = findModel(catalog, sel?.model);
  const label = model ? modelLabel(model) : sel?.model ?? "Choose model";
  const approval = sel?.approval ?? catalog?.default_preset;
  return {
    model: [label, effortLabel(sel?.effort)].filter(Boolean).join(" "),
    toolset: sel?.toolset ?? "No toolset",
    place: sel?.place ?? "Choose place",
    folder: sel?.folder ?? byName(catalog?.places, sel?.place)?.cwd ?? "No folder",
    approval: APPROVAL_NAMES[approval] ?? approval ?? "Default approval",
  };
}

export function settingsPatch(sel) {
  const named = sel?.mode === SELECTION_MODE.ALIAS;
  return {
    alias: named ? sel.alias : null, model: named ? null : sel?.model ?? null,
    toolset: named ? null : sel?.toolset ?? null, place: sel?.place ?? null,
    cwd: sel?.folder ?? null, reasoning_effort: sel?.effort ?? null,
    approval: sel?.approval ?? null, project: sel?.project ?? null,
  };
}

export function allowedPresets(catalog) {
  return (catalog.presets ?? []).filter(({ id, ceiling }) => (id !== "full" && ceiling !== "full") || catalog.allow_full === true)
    .map((preset) => ({ ...preset, label: APPROVAL_NAMES[preset.id] ?? preset.label }));
}
