// Aliases: named model + connection + execution settings. List with connection / place chips, editor in a side peek.

import { api } from "../../core/api.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { aliasControls } from "./form.js";

export const aliasHash = (name) => entityHash("aliases", name);
const DEFAULTS = { place: "local", surface: "read", approval: "auto", skills_mode: "index" };

export async function renderAliases(main, context) {
  const { config, refresh } = context;
  let children = [];
  try { children = (await api.children()).children || []; } catch { /* Local aliases remain editable. */ }
  if (!main.isConnected) return;
  await entityPage(main, context, {
    route: "aliases",
    title: "Aliases",
    subtitle: "Named agents that clients call by name: a model, the connection that serves it, where it runs and what it may use.",
    newLabel: "New alias",
    singular: "alias",
    items: config.aliases || {},
    listTitle: "All aliases",
    emptyText: "No aliases yet. Create one to give a model a name clients can call.",
    defaults: DEFAULTS,
    row: (_name, alias) => ({
      sub: [alias.model, alias.description].filter(Boolean).join(" · ") || null,
      chips: [alias.connection, alias.place || "local"].filter(Boolean),
    }),
    editor: ({ name, isNew, value }) => {
      const { sections, controls } = aliasControls(value, config, children);
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections,
        notice: context.notice,
        back: "#/aliases",
        refresh,
        remove: () => api.deleteAlias(name),
        save: async (target) => {
          await api.putAlias(target, Object.fromEntries(controls.map((control) => [control.key, control.read()])));
          return isNew ? { hash: aliasHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
