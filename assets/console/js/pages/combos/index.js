// Combos: ordered fallbacks over aliases. The first usable candidate wins; limited ones sit out a cooldown.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { field } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { resourcePage, textField } from "../../components/resource-page.js";
import { emptyState, errorState } from "../../components/states.js";
import { timeLabel } from "../../core/format.js";

/** Priority-ordered checklist: tick the aliases to use, move them up or down to set the order. */
export function candidatesField(value, names) {
  const order = [...new Set([...(value || []), ...names])];
  const selected = new Set(value || []);
  const list = el("div", { class: "rows candidates", role: "list" });
  const render = () => list.replaceChildren(...order.map((name, index) => {
    const checkbox = el("input", { type: "checkbox", checked: selected.has(name), "aria-label": `Use ${name}`, onchange: () => {
      if (checkbox.checked) selected.add(name); else selected.delete(name);
      render();
    } });
    const rank = [...order].filter((item) => selected.has(item)).indexOf(name) + 1;
    const move = (offset) => {
      [order[index], order[index + offset]] = [order[index + offset], order[index]];
      render();
      list.dispatchEvent(new Event("input", { bubbles: true }));
    };
    return el("div", { class: "row", role: "listitem" },
      el("span", { class: "row-main" }, el("label", { class: "mono" }, checkbox, " ", name)),
      el("span", { class: "row-status" },
        selected.has(name) ? el("span", { class: "chip" }, `#${rank}`) : el("span", { class: "hint" }, "unused"),
        el("button", { type: "button", class: "btn btn-sm", disabled: index === 0, "aria-label": `Move ${name} up`, onclick: () => move(-1) }, "↑"),
        el("button", { type: "button", class: "btn btn-sm", disabled: index === order.length - 1, "aria-label": `Move ${name} down`, onclick: () => move(1) }, "↓")));
  }));
  render();
  const hint = el("span", { class: "hint" }, "Tried top to bottom. A candidate in cooldown is skipped.");
  return { key: "candidates", node: field("Candidates (in priority order)", list, { hint }), read: () => order.filter((name) => selected.has(name)) };
}

function cooldownCard(state) {
  const runtime = Object.entries(state.pools || {});
  const body = state.error ? errorState(state.error)
    : runtime.length
      ? el("div", { class: "rows" }, runtime.map(([name, value]) => {
        const cooling = Boolean(value.cooldown_until);
        return listRow({
          title: name,
          titleMono: true,
          sub: value.last_error || null,
          meta: [
            cooling ? el("span", { class: "small muted" }, `until ${timeLabel(value.cooldown_until)}`) : null,
            statusChip(cooling ? { tone: "warning", label: "Cooling down" } : { tone: "positive", label: "Ready" }),
          ],
          href: `#/aliases/${encodeSegment(name.split("/").at(-1))}`,
        });
      }))
      : emptyState("No cooldowns recorded. Limited candidates show up here until they recover.");
  return card({ title: "Cooldown state", count: state.error ? null : runtime.length, flush: true, body });
}

export async function renderCombos(main, context) {
  let state;
  try { state = await api.poolState(); } catch (error) { state = { error: error.message }; }
  if (!main.isConnected) return;
  resourcePage(main, context, {
    key: "pools", page: "combos", title: "Combos",
    subtitle: "Fallback chains over aliases. A combo tries its candidates in priority order and skips any that are cooling down after a limit.",
    newLabel: "New combo", listTitle: "All combos", emptyText: "No combos yet. Create one to chain aliases with a fallback order.",
    describe: (value) => (value.candidates || []).join(" → ") || value.description || "",
    put: api.putPool, remove: api.deletePool,
    fields: (value, config) => [
      candidatesField(value.candidates, Object.keys(config.aliases || {})),
      textField("description", value.description, { nullable: true }),
    ],
    extra: cooldownCard(state),
  });
}
