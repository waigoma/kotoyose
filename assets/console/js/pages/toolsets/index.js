// Toolsets: the prompts, MCP servers, skills and delegates a compose alias brings, and the approval preset it starts
// from. The preset choices come from the catalog; the skills modes are the alias form's own list.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { checkGroup, field, fieldGroup, orderedCheckGroup, selectInput, textInput } from "../../components/form.js";
import { SKILLS_MODES } from "../aliases/form.js";
import { catalogNotice, loadCatalog, usedBySection } from "../library-components/sections.js";
import { composeUsers, toolsetBody } from "../library-components/component-model.js";

export const toolsetHash = (name) => entityHash("toolsets", name);

const SKILLS_MODE_LABELS = { index: "Index (name, description, path; agent reads on demand)", inline: "Inline (inject SKILL.md body)" };

function hint(text) {
  return el("span", { class: "hint" }, text);
}

export async function renderToolsets(main, context) {
  const { config, refresh } = context;
  const { catalog, error } = await loadCatalog();
  if (!main.isConnected) return;
  const names = (key) => Object.keys(config[key] || {});
  await entityPage(main, context, {
    route: "toolsets",
    title: "Toolsets",
    subtitle: "What a compose alias brings with it: prompts, MCP servers, skills, delegates and the default approval preset.",
    newLabel: "New toolset",
    singular: "toolset",
    items: config.toolsets || {},
    listTitle: "All toolsets",
    emptyText: "No toolsets yet. Create one to bundle prompts, tools and skills for an alias.",
    notices: [catalogNotice(error)],
    row: (_name, toolset) => ({ sub: toolset.description || null }),
    editor: ({ name, isNew, value }) => {
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const prompts = orderedCheckGroup({ options: names("prompts"), value: value.prompts || [], names: true });
      const mcps = checkGroup({ options: names("mcps"), value: value.mcps || [], names: true });
      const skills = checkGroup({ options: names("skills"), value: value.skills || [], names: true });
      const skillsMode = selectInput(value.skills_mode ?? "index",
        SKILLS_MODES.map((mode) => ({ value: mode, label: SKILLS_MODE_LABELS[mode] ?? mode })), { "aria-label": "Skills mode" });
      const delegates = checkGroup({ options: [...names("aliases"), ...names("pools")], value: value.delegates || [], names: true });
      const presets = (catalog?.presets || []).map((preset) => ({ value: preset.id, label: preset.label }));
      const approval = selectInput(value.approval ?? "", [
        { value: "", label: `Default (${catalog?.default_preset ?? "the server's default"})` },
        ...presets,
      ], { "aria-label": "Default approval preset" });
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [
          field("Description", description),
          fieldGroup("Prompts, in order", prompts.node, { hint: hint("Appended to the system prompt in this order.") }),
          fieldGroup("MCP servers", mcps.node),
          fieldGroup("Skills", skills.node),
          field("Skills mode", skillsMode, { hint: hint("How skills reach the agent.") }),
          fieldGroup("Delegates", delegates.node, { hint: hint("Aliases and combos this toolset may hand work to.") }),
          field("Default approval preset", approval, { hint: hint("The preset a compose alias starts from when it does not choose one.") }),
          isNew ? null : usedBySection(composeUsers(catalog, "toolset", name), "toolset"),
        ],
        notice: context.notice,
        back: "#/toolsets",
        refresh,
        remove: () => api.deleteToolset(name),
        save: async (target) => {
          await api.putToolset(target, toolsetBody({
            description: description.value,
            prompts: prompts.read(),
            mcps: mcps.read(),
            skills: skills.read(),
            skills_mode: skillsMode.value,
            delegates: delegates.read(),
            approval: approval.value,
          }));
          return isNew ? { hash: toolsetHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
