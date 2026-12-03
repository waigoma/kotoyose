// Engines: a model and the connections that serve it. Compose aliases pick an engine, a toolset and a place.
// The effort choices come from the catalog (the driver's steps), never from a Console copy of them.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { checkGroup, field, fieldGroup, orderedCheckGroup, selectInput, textInput } from "../../components/form.js";
import { usedBySection } from "../../components/used-by.js";
import { catalogNotice, loadCatalog, placeMatrixSection } from "../library-components/sections.js";
import { composeUsers, engineBody, engineEffortSteps } from "../library-components/component-model.js";

export const engineHash = (name) => entityHash("engines", name);

function hint(text) {
  return el("span", { class: "hint" }, text);
}

function readNumber(input) {
  const raw = input.value.trim();
  return raw === "" ? null : Number(raw);
}

export async function renderEngines(main, context) {
  const { config, refresh } = context;
  const { catalog, error } = await loadCatalog();
  if (!main.isConnected) return;
  await entityPage(main, context, {
    route: "engines",
    title: "Engines",
    subtitle: "A model and the connections that serve it. Compose aliases pick an engine, a toolset and a place.",
    newLabel: "New engine",
    singular: "engine",
    items: config.engines || {},
    listTitle: "All engines",
    emptyText: "No engines yet. Create one to name a model and the connections that serve it.",
    notices: [catalogNotice(error)],
    row: (_name, engine) => ({ sub: [engine.provider, engine.model].filter(Boolean).join(" · ") || null }),
    editor: ({ name, isNew, value }) => {
      const steps = engineEffortSteps(catalog, isNew ? null : name);
      const provider = textInput(value.provider ?? "", { required: true, "aria-label": "Provider", placeholder: "e.g. claude" });
      const model = textInput(value.model ?? "", { required: true, "aria-label": "Model", placeholder: "model id as the provider names it" });
      const label = textInput(value.label ?? "", { "aria-label": "Label" }, { mono: false });
      const costs = catalog?.costs;
      const cost = selectInput(costs ? (value.cost ?? "") : "",
        [{ value: "", label: "Not set" }, ...(costs ?? [])], { "aria-label": "Cost", disabled: !costs });
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const effort = selectInput(value.effort ?? "", [{ value: "", label: "Default (provider decides)" }, ...steps],
        { "aria-label": "Default effort" });
      const efforts = checkGroup({ options: steps, value: value.efforts || [] });
      const contextWindow = textInput(value.context_window ?? "", { "aria-label": "Context window", type: "number", min: 0 });
      const connectionNames = Object.keys(config.connections || {});
      const connections = orderedCheckGroup({ options: connectionNames, value: value.connections || [], names: true });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [
          field("Provider", provider, { hint: hint("The connection provider this engine uses when no connection is preferred below.") }),
          field("Model", model),
          field("Label", label),
          field("Description", description),
          field("Cost", cost),
          field("Default effort", effort, { hint: hint("Used when an alias or turn does not choose an effort.") }),
          fieldGroup("Allowed efforts", efforts.node, {
            hint: hint(steps.length ? "Leave all unticked to allow every effort the driver offers." : "Choose the effort steps after the engine is saved."),
          }),
          field("Context window", contextWindow, { hint: hint("Tokens. Empty leaves it to the provider.") }),
          fieldGroup("Preferred connections, in order", connectionNames.length || (value.connections || []).length ? connections.node : hint("Nothing defined yet."), {
            hint: hint("Tried top to bottom on each place. Empty uses the connections of the provider."),
          }),
          isNew ? null : usedBySection(composeUsers(catalog, "engine", name), { singular: "engine", who: "compose alias" }),
          isNew ? null : placeMatrixSection((catalog?.engines || []).find((item) => item.name === name) || null),
        ],
        notice: context.notice,
        back: "#/engines",
        refresh,
        remove: () => api.deleteEngine(name),
        save: async (target) => {
          await api.putEngine(target, engineBody({
            provider: provider.value.trim(),
            model: model.value.trim(),
            label: label.value,
            description: description.value,
            cost: costs ? cost.value : value.cost,
            effort: effort.value,
            efforts: efforts.read(),
            context_window: readNumber(contextWindow),
            connections: connections.read(),
          }));
          return isNew ? { hash: engineHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
