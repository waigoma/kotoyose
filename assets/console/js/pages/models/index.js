// Models: the provider catalog and the overrides applied to its entries.
// The effort choices come from the catalog (the driver's steps), never from a Console copy of them.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { checkGroup, field, fieldGroup, orderedCheckGroup, selectInput, textInput } from "../../components/form.js";
import { modelLabel, providerLabel } from "../../components/model-label.js";
import { confirmDiscardChanges, isPeekDirty } from "../../components/peek.js";
import { notice } from "../../components/states.js";
import { usedBySection } from "../../components/used-by.js";
import { catalogNotice, loadCatalog, placeMatrixSection } from "../library-components/sections.js";
import { composeUsers, modelBody, modelEffortSteps } from "../library-components/component-model.js";

const SOURCE_LABELS = { bundled: "Bundled", api: "API", config: "Config" };

export const modelHash = (name) => entityHash("models", name);

function hint(text) {
  return el("span", { class: "hint" }, text);
}

function readNumber(input) {
  const raw = input.value.trim();
  return raw === "" ? null : Number(raw);
}

export async function renderModels(main, context) {
  const { config, refresh } = context;
  const [{ catalog, error }, overrides] = await Promise.all([
    loadCatalog(), api.models().then(({ models }) => ({ models }), (error) => ({ error })),
  ]);
  if (!main.isConnected) return;
  const connectionNames = Object.keys(config.connections || {});
  const providers = [...new Set((catalog?.models ?? []).map(({ provider }) => provider).filter(Boolean))].sort();
  const configured = Object.entries(overrides.models || {}).map(([ref, override]) => {
    const separator = ref.indexOf("/");
    return { model_ref: ref, provider: ref.slice(0, separator), model: ref.slice(separator + 1),
      label: override.label, sources: ["config"] };
  });
  const items = Object.fromEntries((catalog?.models ?? configured).map((model) => [model.model_ref, model]));
  const status = el("span", { class: "hint", role: "status" }, context.notice === SAVED ? null : context.notice);
  const refreshButton = el("button", { class: "btn", type: "button", onclick: async () => {
    if (isPeekDirty() && !await confirmDiscardChanges()) return;
    refreshButton.disabled = true;
    status.textContent = "";
    try {
      const { providers = {}, errors = {} } = await api.refreshModels();
      const message = ["List refreshed",
        ...Object.entries(providers).map(([provider, count]) => `${providerLabel(provider)}: ${count}`),
        ...Object.entries(errors).map(([connection, reason]) => `${connection}: ${reason}`),
      ].join(" · ");
      if (main.isConnected) {
        status.textContent = message;
        await refresh({ notice: message });
      }
    } catch (error) {
      status.textContent = error.message;
    } finally {
      refreshButton.disabled = false;
    }
  } }, "Refresh list");
  await entityPage(main, context, {
    route: "models",
    title: "Models",
    subtitle: "Models available through connected providers.",
    newLabel: "Add model",
    singular: "model",
    items,
    listTitle: "All models",
    emptyText: "No models available.",
    notices: [catalogNotice(error), overrides.error ? notice(`Could not load model overrides: ${overrides.error.message}`) : null, status],
    headerActions: [refreshButton],
    groupBy: (model) => providerLabel(model.provider),
    row: (_ref, model) => ({
      title: modelLabel(model),
      sub: [model.model, ...(model.sources || []).map((source) => SOURCE_LABELS[source] || source),
        ...Object.entries(model.places || {}).map(([place, cell]) => `${place}: ${cell.connection || cell.error}`)].join(" · "),
    }),
    editor: ({ name, isNew, value: entry }) => {
      if (overrides.error) throw overrides.error;
      const value = overrides.models?.[name] || {};
      const steps = modelEffortSteps(catalog, name);
      const provider = selectInput(undefined, providers, { required: true, "aria-label": "Provider" });
      const label = textInput(value.label ?? "", { "aria-label": "Label" }, { mono: false });
      const costs = catalog?.costs;
      const cost = selectInput(costs ? (value.cost ?? "") : "",
        [{ value: "", label: "Not set" }, ...(costs ?? [])], { "aria-label": "Cost", disabled: !costs });
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const effort = selectInput(value.effort ?? "", [{ value: "", label: "Default (provider decides)" }, ...steps],
        { "aria-label": "Default effort" });
      const efforts = checkGroup({ options: steps, value: value.efforts?.length ? value.efforts : steps });
      const contextWindow = textInput(value.context_window ?? "", { "aria-label": "Context window", type: "number", min: 0 });
      const connections = orderedCheckGroup({ options: connectionNames, value: value.connections || [], names: true });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        nameLabel: isNew ? "Model ID" : "Model reference",
        validate: (raw) => raw.trim() ? { name: raw.trim() } : { error: "Model ID is required." },
        beside: isNew ? [field("Provider", provider)] : [],
        sections: [
          field("Label", label),
          field("Description", description),
          field("Default effort", effort, { hint: hint("Used when an alias or turn does not choose an effort.") }),
          fieldGroup("Allowed efforts", efforts.node, {
            hint: hint(steps.length ? "Untick any effort to restrict the choices. An empty list uses the defaults." : "Choose the effort steps after the model is saved."),
          }),
          field("Context window", contextWindow, { hint: hint("Tokens. Empty leaves it to the provider.") }),
          field("Cost", cost),
          fieldGroup("Preferred connections, in order", connectionNames.length || (value.connections || []).length ? connections.node : hint("Nothing defined yet."), {
            hint: hint("Tried top to bottom on each place. Empty uses the connections of the provider."),
          }),
          isNew ? null : usedBySection(composeUsers(catalog, "model", name), { singular: "model", who: "compose alias" }),
          isNew ? null : placeMatrixSection(entry),
        ],
        notice: context.notice,
        back: "#/models",
        refresh,
        removeLabel: entry?.sources?.some((source) => source !== "config") ? "Reset overrides" : "Delete",
        remove: overrides.models?.[name] ? () => api.deleteModel(name) : null,
        save: async (target) => {
          if (isNew && !provider.value) throw new Error("Choose a connected provider.");
          const ref = isNew ? `${provider.value}/${target}` : target;
          const selectedEfforts = efforts.read();
          await api.putModel(ref, modelBody({
            label: label.value,
            description: description.value,
            cost: costs ? cost.value : value.cost,
            effort: effort.value,
            efforts: selectedEfforts.length === steps.length && !value.efforts?.length ? [] : selectedEfforts,
            context_window: readNumber(contextWindow),
            connections: connections.read(),
          }));
          return isNew ? { hash: modelHash(ref) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
