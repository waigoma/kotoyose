// Models: the provider catalog and the overrides applied to its entries.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { effortStepsFor } from "../../core/model-catalog.js";
import { descriptionField, itemList, propertyRows } from "../../components/settings-parts.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { selectInput, textInput } from "../../components/form.js";
import { modelLabel, providerLabel } from "../../components/model-label.js";
import { confirmDiscardChanges, isPeekDirty } from "../../components/peek.js";
import { notice } from "../../components/states.js";
import { usedBySection } from "../../components/used-by.js";
import { catalogNotice, loadCatalog, placeMatrixSection } from "../library-components/sections.js";
import { composeUsers, modelBody } from "../library-components/component-model.js";
import { modelEffortFields } from "./model-efforts.js";
import { automaticCostLabel } from "./model-cost.js";
import { COST_TIERS, costTier, modelRow } from "./model-row.js";

export const modelHash = (name) => entityHash("models", name);

function readNumber(input) {
  const raw = input.value.trim();
  return raw === "" ? null : Number(raw);
}

/** "1 · cheapest" … "5 · most expensive" for the tiers the server accepts. */
function costChoices(costs) {
  return costs.map((cost) => {
    const tier = costTier(cost);
    const note = tier === 1 ? " · cheapest" : tier === COST_TIERS ? " · most expensive" : "";
    return { value: String(cost), label: `${cost}${note}` };
  });
}

/** Both prices, or null when both are empty; one without the other is an error. */
function readPrice(input, output) {
  const price = { input: readNumber(input), output: readNumber(output) };
  if (price.input === null && price.output === null) return null;
  if (price.input === null || price.output === null) throw new Error("Set both the input and the output price, or neither.");
  return price;
}

export async function renderModels(main, context) {
  const { refresh } = context;
  const [{ catalog, error }, overrides] = await Promise.all([
    loadCatalog(), api.models().then(({ models }) => ({ models }), (error) => ({ error })),
  ]);
  if (!main.isConnected) return;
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
  return entityPage(main, context, {
    route: "models",
    title: "Models",
    subtitle: "What each provider offers and where it runs.",
    newLabel: "Add model",
    singular: "model",
    items,
    emptyText: "No models available.",
    notices: [catalogNotice(error),
      overrides.error ? notice(`Could not load model overrides: ${overrides.error.message}`) : null, status],
    headerActions: [refreshButton],
    groupBy: (model) => providerLabel(model.provider),
    searchText: (ref, model) => `${modelLabel(model)} ${ref}`,
    // The server orders the catalog: provider, then each family's newest model, by price.
    ordered: true,
    row: (_ref, model) => modelRow(model),
    editor: ({ name, isNew, value: entry }) => {
      if (overrides.error) throw overrides.error;
      const value = overrides.models?.[name] || {};
      const steps = entry?.effort_options ?? effortStepsFor(catalog, name);
      const provider = selectInput(undefined, providers, { required: true, "aria-label": "Provider" });
      const label = textInput(value.label ?? "", { "aria-label": "Label" }, { mono: false });
      const costs = catalog?.costs;
      const savedCost = costTier(value.cost);
      // The price in effect (bundled or saved) shows through empty fields.
      const shownPrice = value.price ?? entry?.price ?? null;
      const priceInput = (key, label) => textInput(value.price?.[key] ?? "", {
        "aria-label": label, type: "number", min: 0, step: "any", placeholder: shownPrice?.[key] ?? "",
      });
      const inputPrice = priceInput("input", "Input price");
      const outputPrice = priceInput("output", "Output price");
      const catalogOutputPrice = value.price ? null : entry?.price?.output;
      const bundledCost = value.cost == null && value.price == null ? costTier(entry?.cost) : null;
      const autoLabel = () => automaticCostLabel(readNumber(outputPrice) ?? catalogOutputPrice, bundledCost);
      const cost = selectInput(costs && savedCost ? String(savedCost) : "",
        [{ value: "", label: autoLabel() }, ...costChoices(costs ?? [])], { "aria-label": "Cost", disabled: !costs });
      const autoOption = cost.children[0];
      outputPrice.addEventListener("input", () => { autoOption.textContent = autoLabel(); });
      const description = descriptionField(value.description);
      const effortFields = modelEffortFields(steps, value, isNew);
      const contextWindow = textInput(value.context_window ?? "", { "aria-label": "Context window", type: "number", min: 0 });
      const connectionOptions = entry?.connection_options ?? (entry?.connections ?? []).map(({ name }) => name);
      const connections = itemList({
        unit: "connection", items: value.connections ?? [], ordered: true, menuMode: "add",
        options: connectionOptions.map((name) => ({ value: name, label: name })),
      });
      // Track the raw price fields so an incomplete pair can be edited before save validation runs.
      const snapshot = () => JSON.stringify([
        label.value, description.value, cost.value, inputPrice.value, outputPrice.value,
        effortFields.read(), contextWindow.value, connections.read(),
      ]);
      let savedFields = snapshot();
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        title: isNew ? undefined : modelLabel(entry),
        nameLabel: isNew ? "Model ID" : "Model reference",
        validate: (raw) => raw.trim() ? { name: raw.trim() } : { error: "Model ID is required." },
        className: "model-editor",
        isChanged: isNew ? null : () => snapshot() !== savedFields,
        header: { description, badge: isNew ? null : el("span", { class: "model-ref mono hint" }, name) },
        sections: [
          propertyRows([
            ...(isNew ? [{ label: "Provider", control: provider }] : []),
            { label: "Label", control: label },
            ...effortFields.rows,
            { label: "Context window", control: contextWindow, hint: "Tokens. Empty leaves it to the provider." },
            { label: "Cost", control: cost, hint: "Auto follows the output price." },
            { label: "Input price", control: inputPrice, hint: "USD per 1M tokens." },
            { label: "Output price", control: outputPrice, hint: "Empty uses the bundled price." },
            { label: "Preferred connections, in order",
              control: el("div", { role: "group", "aria-label": "Preferred connections, in order" },
                isNew ? el("p", { class: "hint" }, "Save the model to choose connections.") : connections.node),
              hint: "Tried top to bottom on each place. Empty uses the connections of the provider." },
          ]),
          isNew ? null : usedBySection(composeUsers(catalog, "model", name), { singular: "model", who: "compose alias" }),
          isNew ? null : placeMatrixSection(entry),
        ],
        notice: context.notice === SAVED ? SAVED : null,
        back: "#/models",
        refresh,
        removeLabel: entry?.sources?.some((source) => source !== "config") ? "Reset overrides" : "Delete",
        remove: overrides.models?.[name] ? () => api.deleteModel(name) : null,
        save: async (target) => {
          if (isNew && !provider.value) throw new Error("Choose a connected provider.");
          const ref = isNew ? `${provider.value}/${target}` : target;
          const submittedFields = snapshot();
          await api.putModel(ref, modelBody({
            label: label.value,
            description: description.value,
            cost: costs ? (cost.value ? Number(cost.value) : null) : value.cost,
            price: readPrice(inputPrice, outputPrice),
            ...effortFields.read(),
            context_window: readNumber(contextWindow),
            connections: connections.read(),
          }));
          savedFields = submittedFields;
          return isNew ? { hash: modelHash(ref) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
