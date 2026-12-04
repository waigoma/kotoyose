// One model in the Models list, built for scanning: the label, its id, then fixed columns (efforts, context window,
// cost, sources, places) so the same fact lines up from row to row.

import { el } from "../../core/dom.js";
import { effortLabel, modelLabel } from "../../components/model-label.js";

const SOURCE_LABELS = { bundled: "Bundled", api: "API", config: "Config" };
const EFFORT_SHORT = { minimal: "min", medium: "med", xhigh: "xhigh" };
/** The list's column headings, in the order of the row's cells. */
export const MODEL_COLUMNS = [["efforts", "Efforts"], ["context", "Context"], ["cost", "Cost"], ["sources", "Source"], ["places", "Runs on"]];
/** Cost tiers run 1 (cheapest) to 5; a server or config from before them may still say low / medium / high. */
export const COST_TIERS = 5;
const LEGACY_COSTS = { low: 1, medium: 3, high: 5 };

/** The tier 1–5 of a cost value, or null when unknown. */
export function costTier(cost) {
  const tier = typeof cost === "string" ? LEGACY_COSTS[cost] ?? Number(cost) : cost;
  return Number.isInteger(tier) && tier >= 1 && tier <= COST_TIERS ? tier : null;
}

/** "4", "0.10", "7.50": a price in USD as a price list writes it. */
export function priceLabel(usd) {
  return Number.isInteger(usd) ? String(usd) : usd.toFixed(2);
}

const validPrice = (price) => Number.isFinite(price?.input) && Number.isFinite(price?.output) ? price : null;

/** "200k", "1M", "1.5M" for a token count; null when unknown. */
export function contextLabel(tokens) {
  if (!Number.isFinite(tokens) || tokens <= 0) return null;
  if (tokens >= 1_000_000) return `${Number((tokens / 1_000_000).toFixed(1))}M`;
  if (tokens >= 1000) return `${Math.round(tokens / 1000)}k`;
  return String(tokens);
}

/**
 * The row's facts, DOM-free: efforts (with the default marked), context window, cost tier (1–5) with the price
 * per 1M tokens, sources and one availability entry per place.
 */
export function modelFacts(model) {
  const efforts = (model.efforts ?? []).map((step) => ({ step, short: EFFORT_SHORT[step] ?? step, isDefault: step === model.effort }));
  const tier = costTier(model.cost);
  const price = validPrice(model.price);
  return {
    label: modelLabel(model),
    id: model.model ?? model.model_ref,
    efforts,
    context: contextLabel(model.context_window),
    cost: tier ? { tier, of: COST_TIERS } : null,
    price: price && { input: `$${priceLabel(price.input)}`, output: `$${priceLabel(price.output)}` },
    sources: (model.sources ?? []).map((source) => ({ source, label: SOURCE_LABELS[source] ?? source })),
    places: Object.entries(model.places ?? {}).map(([place, cell]) => ({
      place, ok: Boolean(cell?.connection), detail: cell?.connection ? `via ${cell.connection}` : (cell?.error ?? "Unavailable"),
    })),
  };
}

const cell = (name, children, title = null) => el("span", { class: `model-cell model-${name}`, title }, children);

/** "low–max" for three steps or more, "low · high" for fewer: the steps a model offers, in one short run. */
export function effortRange(efforts) {
  const shorts = efforts.map(({ short }) => short);
  return shorts.length > 2 ? `${shorts[0]}–${shorts.at(-1)}` : shorts.join(" · ");
}

/** The class of every model row (and the heading row): without a context window anywhere, that column goes. */
export const modelRowClass = (withContext) => withContext ? "model-row" : "model-row no-context";

/** The heading row over the model rows, laid out on the same columns. */
export function modelColumnsHead(withContext = true) {
  return el("div", { class: `${modelRowClass(withContext)} model-head`, "aria-hidden": "true" },
    el("span", { class: "row-main" }, "Model"),
    MODEL_COLUMNS.filter(([name]) => withContext || name !== "context")
      .map(([name, label]) => el("span", { class: `model-cell model-${name}` }, label)));
}

/** listRow options for one model; `withContext` keeps the context column. */
export function modelRow(model, { withContext = true } = {}) {
  const facts = modelFacts(model);
  const effortTitle = facts.efforts.length
    ? `Efforts: ${facts.efforts.map(({ step, isDefault }) => `${effortLabel(step)}${isDefault ? " (default)" : ""}`).join(", ")}`
    : null;
  const fallback = facts.efforts.find(({ isDefault }) => isDefault);
  return {
    className: modelRowClass(withContext),
    title: facts.label,
    sub: el("span", { class: "mono model-id" }, facts.id),
    meta: [
      cell("efforts", facts.efforts.length ? [
        el("span", { class: "effort-range" }, effortRange(facts.efforts)),
        fallback ? el("span", { class: "effort-default", "data-effort": fallback.step }, fallback.short) : null,
      ] : null, effortTitle),
      withContext ? cell("context", facts.context, facts.context ? `Context window: ${model.context_window.toLocaleString("en")} tokens` : null) : null,
      cell("cost", [
        facts.cost && el("span", { class: "cost-tier", title: `Cost: ${facts.cost.tier} of ${facts.cost.of}` },
          el("span", { class: "cost-on" }, "$".repeat(facts.cost.tier)),
          el("span", { class: "cost-off" }, "$".repeat(facts.cost.of - facts.cost.tier))),
        facts.price && el("span", { class: "cost-price", title: "per 1M tokens, input / output" },
          `${facts.price.input} / ${facts.price.output}`),
      ]),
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
