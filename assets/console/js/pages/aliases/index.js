// Aliases: named model + connection + execution settings. List with connection / place chips, editor in a side peek.

import { modelWithEffortLabel } from "../../components/model-label.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { loadTagsByName, tagsField } from "../../components/tags-field.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import { aliasComposePrefill } from "./alias-model.js";
import { aliasForm } from "./form.js";

export const aliasHash = (name) => entityHash("aliases", name);
const DEFAULTS = { place: "local", surface: "read", approval: "auto", skills_mode: "index" };

export async function renderAliases(main, context) {
  const { config, refresh } = context;
  const loadChildren = async () => {
    try { return (await api.children()).children || []; } catch { return []; /* Local aliases remain editable. */ }
  };
  const [children, { catalog, error }, tags] = await Promise.all([loadChildren(), loadCatalog(), loadTagsByName("alias")]);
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
    notices: [catalogNotice(error)],
    tagKind: "alias",
    tagsByName: tags.byName,
    row: (_name, alias) => ({
      sub: [alias.compose ? modelWithEffortLabel(catalog, alias.compose.model, alias.compose.effort) : alias.model, alias.description].filter(Boolean).join(" · ") || null,
      meta: el("span", { class: "row-tags" }, [alias.connection, alias.compose?.place || alias.place || "local"].filter(Boolean)
        .map((tag) => el("span", { class: "place-tag" }, tag))),
    }),
    editor: ({ name, isNew, value }) => {
      const compose = isNew ? aliasComposePrefill(context.query) : null;
      const { sections, body } = aliasForm(compose ? { ...value, compose } : value, { config, children, catalog });
      const tagList = tagsField("alias", isNew ? null : name, isNew ? [] : (tags.byName?.[name] ?? []), { error: tags.error });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [...sections, tagList.node],
        notice: context.notice,
        back: "#/aliases",
        refresh,
        remove: () => api.deleteAlias(name),
        save: async (target) => {
          await api.putAlias(target, body());
          await tagList.save(target);
          return isNew ? { hash: aliasHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
