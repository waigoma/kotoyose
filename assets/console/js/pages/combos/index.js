// Combos: ordered fallbacks over aliases. The first usable candidate wins; limited ones sit out a cooldown.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { field, fieldGroup, orderedCheckGroup, textInput } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { emptyState, errorState } from "../../components/states.js";
import { timeLabel } from "../../core/format.js";

/** Priority-ordered checklist: tick the aliases to use, move them up or down to set the order. */
export function candidatesField(value, names) {
  const group = orderedCheckGroup({ options: names, value: value || [], names: true, ranks: true, unusedText: "unused" });
  const hint = el("span", { class: "hint" }, "Tried top to bottom. A candidate in cooldown is skipped.");
  return { key: "candidates", node: fieldGroup("Candidates (in priority order)", group.node, { hint }), read: group.read };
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
  const { config, refresh } = context;
  let state;
  try { state = await api.poolState(); } catch (error) { state = { error: error.message }; }
  if (!main.isConnected) return;
  await entityPage(main, context, {
    route: "combos",
    title: "Combos",
    subtitle: "Fallback chains over aliases. A combo tries its candidates in priority order and skips any that are cooling down after a limit.",
    newLabel: "New combo",
    singular: "combo",
    items: config.pools || {},
    listTitle: "All combos",
    emptyText: "No combos yet. Create one to chain aliases with a fallback order.",
    row: (_name, value) => ({ sub: (value.candidates || []).join(" → ") || value.description || null }),
    extra: cooldownCard(state),
    editor: ({ name, isNew, value }) => {
      const candidates = candidatesField(value.candidates, Object.keys(config.aliases || {}));
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [candidates.node, field("Description", description)],
        notice: context.notice,
        back: "#/combos",
        refresh,
        remove: () => api.deletePool(name),
        save: async (target) => {
          await api.putPool(target, { candidates: candidates.read(), description: description.value.trim() || null });
          return isNew ? { hash: entityHash("combos", target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
