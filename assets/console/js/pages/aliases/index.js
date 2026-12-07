// Aliases: list named agents and edit their model, execution and resources.

import { modelWithEffortLabel } from "../../components/model-label.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { loadTags, tagChips } from "../../components/tags-field.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import { aliasComposePrefill } from "./alias-model.js";
import { aliasForm } from "./form.js";

export const aliasHash = (name) => entityHash("aliases", name);
const DEFAULTS = { place: "local", surface: "read", approval: "auto", skills_mode: "index" };

/** Render the alias list and selected editor. */
export async function renderAliases(main, context) {
  const { config, refresh } = context;
  const loadChildren = async () => {
    try { return (await api.children()).children || []; } catch { return []; /* Local aliases remain editable. */ }
  };
  const [children, { catalog, error }, { tags, error: tagsError }, mcpStatus] = await Promise.all([loadChildren(), loadCatalog(), loadTags(),
    Promise.resolve().then(() => api.mcpStatus()).catch(() => null)]);
  if (!main.isConnected) return;
  const aliasTags = tags?.alias;
  await entityPage(main, context, {
    route: "aliases",
    title: "Aliases",
    subtitle: "Named agents: a model, where it runs and what it may use.",
    newLabel: "New alias",
    singular: "alias",
    items: config.aliases || {},
    listTitle: "All aliases",
    emptyText: "No aliases yet. Create one to give a model a name clients can call.",
    defaults: DEFAULTS,
    notices: [catalogNotice(error)],
    tagKind: "alias",
    tagsByName: aliasTags,
    row: (_name, alias) => ({
      sub: alias.description || null,
      aside: el("span", {}, alias.compose
        ? modelWithEffortLabel(catalog, alias.compose.model, alias.compose.effort)
        : alias.model),
    }),
    editor: ({ name, isNew, value }) => {
      const compose = isNew ? aliasComposePrefill(context.query) : null;
      const { sections, body, description } = aliasForm(compose ? { ...value, compose } : value, { config, children, catalog, mcpStatus, tags });
      const tagList = tagChips("alias", isNew ? null : name, isNew ? [] : (aliasTags?.[name] ?? []), { error: tagsError, suggestions: Object.values(aliasTags || {}).flat() });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        layout: "header",
        header: { description, tags: tagList.node },
        sections,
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
      return { body: form, isDirty, hideHead: true };
    },
  });
}
