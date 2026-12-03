// One model in the Models list, built for scanning: the label, its id, then fixed columns (efforts, context window,
// cost, sources, places) so the same fact lines up from row to row.

import { el } from "../../core/dom.js";
import { effortLabel, modelLabel } from "../../components/model-label.js";

const SOURCE_LABELS = { bundled: "Bundled", api: "API", config: "Config" };
const EFFORT_SHORT = { minimal: "min", medium: "med", xhigh: "xhigh" };
const COST_STEPS = ["low", "medium", "high"];

/** "200k", "1M", "1.5M" for a token count; null when unknown. */
export function contextLabel(tokens) {
  if (!Number.isFinite(tokens) || tokens <= 0) return null;
  if (tokens >= 1_000_000) return `${Number((tokens / 1_000_000).toFixed(1))}M`;
  if (tokens >= 1000) return `${Math.round(tokens / 1000)}k`;
  return String(tokens);
}

/**
 * The row's facts, DOM-free: efforts (with the default marked), context window, cost tier (1–3 of 3), sources and
 * one availability entry per place.
 */
export function modelFacts(model) {
  const efforts = (model.efforts ?? []).map((step) => ({ step, short: EFFORT_SHORT[step] ?? step, isDefault: step === model.effort }));
  const tier = COST_STEPS.indexOf(model.cost) + 1;
  return {
    label: modelLabel(model),
    id: model.model ?? model.model_ref,
    efforts,
    context: contextLabel(model.context_window),
    cost: tier > 0 ? { tier, of: COST_STEPS.length, name: model.cost } : null,
    sources: (model.sources ?? []).map((source) => ({ source, label: SOURCE_LABELS[source] ?? source })),
    places: Object.entries(model.places ?? {}).map(([place, cell]) => ({
      place, ok: Boolean(cell?.connection), detail: cell?.connection ? `via ${cell.connection}` : (cell?.error ?? "Unavailable"),
    })),
  };
}

const cell = (name, children, title = null) => el("span", { class: `model-cell model-${name}`, title }, children);

/** listRow options for one model. */
export function modelRow(model) {
  const facts = modelFacts(model);
  const effortTitle = facts.efforts.length
    ? `Efforts: ${facts.efforts.map(({ step, isDefault }) => `${effortLabel(step)}${isDefault ? " (default)" : ""}`).join(", ")}`
    : null;
  return {
    className: "model-row",
    title: facts.label,
    sub: el("span", { class: "mono model-id" }, facts.id),
    meta: [
      cell("efforts", facts.efforts.map(({ step, short, isDefault }) =>
        el("span", { class: isDefault ? "effort-step is-default" : "effort-step", "data-effort": step }, short)), effortTitle),
      cell("context", facts.context, facts.context ? `Context window: ${model.context_window.toLocaleString("en")} tokens` : null),
      cell("cost", facts.cost && [
        el("span", { class: "cost-on" }, "$".repeat(facts.cost.tier)),
        el("span", { class: "cost-off" }, "$".repeat(facts.cost.of - facts.cost.tier)),
      ], facts.cost && `Cost: ${facts.cost.name}`),
      cell("sources", facts.sources.map(({ source, label }) => el("span", { class: `source-badge is-${source}` }, label))),
      cell("places", facts.places.length
        ? facts.places.map(({ place, ok, detail }) => el("span", { class: "place-state", title: `${place}: ${detail}` },
          el("span", { class: ok ? "dot positive" : "dot negative", "aria-hidden": "true" }),
          el("span", { class: "place-state-name" }, place),
          el("span", { class: "sr-only" }, ok ? ` ${detail}` : ` unavailable: ${detail}`)))
        : el("span", { class: "muted" }, "No place")),
    ],
  };
}
