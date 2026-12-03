// Combos: ordered fallbacks over models. The first usable candidate wins; limited ones sit out a cooldown.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { field, fieldGroup, selectInput, textInput } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { errorState } from "../../components/states.js";
import { effortLabel, findModel, modelLabel, modelWithEffortLabel, modelEffortInput, splitCooldownKey } from "../../components/model-label.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import { timeLabel } from "../../core/format.js";

export function candidatesField(value, catalog) {
  const list = el("div", { class: "stack" });
  const choices = (catalog?.models || []).map((model) => ({ value: model.model_ref, label: modelLabel(model) }));
  const rows = [];
  const changed = () => {
    draw();
    list.dispatchEvent(new Event("input", { bubbles: true }));
  };
  function add(candidate = {}) {
    const model = selectInput(candidate.model, choices, { "aria-label": "Candidate model", required: true });
    const effort = modelEffortInput(catalog, model, candidate.effort);
    rows.push({ model, effort });
  }
  function draw() {
    list.replaceChildren(...rows.map(({ model, effort }, index) => {
      const move = (offset) => {
        const next = index + offset;
        [rows[index], rows[next]] = [rows[next], rows[index]];
        changed();
        model.focus();
      };
      return el("div", { class: "form-section combo-candidate" },
        el("h3", { class: "field-label" }, `Candidate ${index + 1}`),
        el("div", { class: "form-grid" }, field("Model", model), field("Effort", effort)),
        el("div", { class: "ordered-moves" },
          el("button", { type: "button", class: "btn btn-sm", disabled: index === 0,
            "aria-label": `Move candidate ${index + 1} up`, onclick: () => move(-1) }, "↑"),
          el("button", { type: "button", class: "btn btn-sm", disabled: index === rows.length - 1,
            "aria-label": `Move candidate ${index + 1} down`, onclick: () => move(1) }, "↓"),
          el("button", { type: "button", class: "btn btn-sm", onclick: () => {
            rows.splice(index, 1);
            changed();
          } }, "Remove")));
    }));
  }
  for (const candidate of value || []) add(candidate);
  draw();
  const addButton = el("button", { type: "button", class: "btn btn-sm", disabled: choices.length === 0, onclick: () => {
    add();
    changed();
    rows.at(-1).model.focus();
  } }, "Add candidate");
  return {
    node: fieldGroup("Candidates (in priority order)", el("div", { class: "stack" }, list, addButton), {
      hint: el("span", { class: "hint" }, "Tried top to bottom. A candidate in cooldown is skipped."),
    }),
    read: () => rows.map(({ model, effort }) => ({ model: model.value, ...(effort.value ? { effort: effort.value } : {}) })),
  };
}

const cooldownLabel = (seconds) => seconds < 60 ? `${seconds}s`
  : seconds < 3600 ? `${Math.round(seconds / 60)}m` : `${Number((seconds / 3600).toFixed(1))}h`;

/** A combo's list row: its candidates as a compact chain, the cooldown on the right. */
function comboRow(value, catalog) {
  const steps = (value.candidates || []).map(({ model, effort }, index) => [
    index ? el("span", { class: "combo-arrow", "aria-hidden": "true" }, "→") : null,
    el("span", { class: "combo-step" }, modelLabel(findModel(catalog, model) || { model_ref: model }),
      effort ? el("span", { class: "combo-step-effort" }, ` ${effortLabel(effort)}`) : null),
  ]);
  const cooldown = Number(value.cooldown_seconds);
  return {
    sub: steps.length
      ? el("span", { class: "combo-chain", "aria-label": (value.candidates || []).map(({ model, effort }) => modelWithEffortLabel(catalog, model, effort)).join(" then ") }, steps)
      : value.description || null,
    meta: Number.isFinite(cooldown) && cooldown > 0
      ? el("span", { class: "small muted", title: "How long a limited candidate is skipped" }, `${cooldownLabel(cooldown)} cooldown`)
      : null,
  };
}

/** The candidates cooling down now (or the error reading them); nothing at all while none is recorded. */
function cooldownCard(state, catalog) {
  const runtime = Object.entries(state.pools || {});
  if (!state.error && !runtime.length) return null;
  const body = state.error ? errorState(state.error)
    : runtime.length
      ? el("div", { class: "rows" }, runtime.map(([name, value]) => {
        const [connection, ref] = splitCooldownKey(name);
        const cooling = Date.parse(value.cooldown_until) > Date.now();
        return listRow({
          title: [connection, modelLabel(findModel(catalog, ref) || { model_ref: ref })].filter(Boolean).join(" · "),
          titleMono: true,
          sub: value.last_error || null,
          meta: [
            cooling ? el("span", { class: "small muted" }, `until ${timeLabel(value.cooldown_until)}`) : null,
            statusChip(cooling ? { tone: "warning", label: "Cooling down" } : { tone: "positive", label: "Ready" }),
          ],
          href: `#/models/${encodeSegment(ref)}`,
        });
      }))
      : null;
  return card({ title: "Cooldown state", count: state.error ? null : runtime.length, flush: true, body });
}

export async function renderCombos(main, context) {
  const { config, refresh } = context;
  const [state, { catalog, error }] = await Promise.all([
    api.poolState().catch((error) => ({ error: error.message })), loadCatalog(),
  ]);
  if (!main.isConnected) return;
  await entityPage(main, context, {
    route: "combos",
    title: "Combos",
    subtitle: "Fallback chains: candidates in order, skipping any that are cooling down.",
    newLabel: "New combo",
    singular: "combo",
    items: config.pools || {},
    listTitle: "All combos",
    emptyText: "No combos yet. Create one to chain models with a fallback order.",
    row: (_name, value) => comboRow(value, catalog),
    notices: [catalogNotice(error)],
    extra: cooldownCard(state, catalog),
    editor: ({ name, isNew, value }) => {
      const candidates = candidatesField(value.candidates, catalog);
      const cooldown = textInput(value.cooldown_seconds ?? "", {
        type: "number", min: 0, "aria-label": "Cooldown seconds",
      });
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [candidates.node, field("Cooldown seconds", cooldown), field("Description", description)],
        notice: context.notice,
        back: "#/combos",
        refresh,
        remove: () => api.deletePool(name),
        save: async (target) => {
          await api.putPool(target, {
            candidates: candidates.read(),
            ...(cooldown.value === "" ? {} : { cooldown_seconds: Number(cooldown.value) }),
            description: description.value.trim() || null,
          });
          return isNew ? { hash: entityHash("combos", target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
