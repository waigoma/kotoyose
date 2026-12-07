// Toolsets: the prompts, MCP servers, skills and delegates a compose alias brings, and the approval preset it starts
// from. The preset choices come from the catalog; the skills modes are shared with the alias form.

import { modelChoices } from "../../components/model-label.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { checkbox, checkGroup, checkRow, field, fieldGroup, formSection, orderedCheckGroup, selectInput, textInput } from "../../components/form.js";
import { loadTagsByName, tagsField } from "../../components/tags-field.js";
import { SKILLS_MODES, SKILLS_MODE_LABELS } from "../../core/skills-modes.js";
import { usedBySection } from "../../components/used-by.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import { TEAM_COMPONENTS, composeUsers, presetChoices, toolsetBody } from "../library-components/component-model.js";

export const toolsetHash = (name) => entityHash("toolsets", name);

function hint(text) {
  return el("span", { class: "hint" }, text);
}

function teamEditor(team, catalog) {
  const enabled = checkbox(Boolean(team));
  const components = TEAM_COMPONENTS.map(([key, label]) => ({
    key, label,
    ...checkGroup({ options: key === "models" ? modelChoices(catalog) : (catalog?.[key] || []).map(({ name }) => name), value: team?.[key], names: true }),
  }));
  const maxApproval = selectInput(team?.max_approval ?? "", presetChoices(catalog), { "aria-label": "Maximum approval preset" });
  const fields = el("div", { hidden: !enabled.checked },
    ...components.map(({ label, node }) => fieldGroup(label, node)),
    field("Maximum approval preset", maxApproval));
  enabled.addEventListener("change", () => { fields.hidden = !enabled.checked; });
  return {
    node: fieldGroup("Team frame", el("div", { class: "stack" },
      checkRow(enabled, "Allow delegation by composition"), fields)),
    read: () => ({
      enabled: enabled.checked,
      ...Object.fromEntries(components.map(({ key, read }) => [key, read()])),
      max_approval: maxApproval.value,
    }),
  };
}

function backgroundEditor(background) {
  const autoWake = textInput(background?.auto_wake ?? "", {
    type: "number", min: 0, max: 200, step: 1, placeholder: "30", "aria-label": "Auto-wake turns",
  });
  const timeoutMinutes = textInput(background?.timeout_minutes ?? "", {
    type: "number", min: 1, max: 1440, step: 1, placeholder: "60", "aria-label": "Child timeout (minutes)",
  });
  return {
    node: fieldGroup("Background", el("div", { class: "form-grid" },
      field("Auto-wake turns", autoWake, { hint: hint("Consecutive auto-resumes before pausing (0–200; 0 disables; default 30).") }),
      field("Child timeout (minutes)", timeoutMinutes, { hint: hint("Default timeout for async subagents without alias timeout (1–1440; default 60).") }))),
    read: () => ({
      auto_wake: autoWake.value,
      timeout_minutes: timeoutMinutes.value,
    }),
  };
}

export async function renderToolsets(main, context) {
  const { config, refresh } = context;
  const { catalog, error } = await loadCatalog();
  const tags = await loadTagsByName("toolset");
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
    tagKind: "toolset",
    tagsByName: tags.byName,
    row: (_name, toolset) => ({ sub: toolset.description || null }),
    editor: ({ name, isNew, value }) => {
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      // Same control and empty state as the alias form's library references.
      const reference = (options, selected) => {
        const group = orderedCheckGroup({ options, value: selected || [], names: true });
        return { ...group, shown: options.length || (selected || []).length ? group.node : hint("Nothing defined yet.") };
      };
      const prompts = reference(names("prompts"), value.prompts);
      const mcps = reference(names("mcps"), value.mcps);
      const skills = reference(names("skills"), value.skills);
      const skillsMode = selectInput(value.skills_mode ?? "index",
        SKILLS_MODES.map((mode) => ({ value: mode, label: SKILLS_MODE_LABELS[mode] ?? mode })), { "aria-label": "Skills mode" });
      const delegates = reference([...names("aliases"), ...names("pools")], value.delegates);
      const approval = selectInput(value.approval ?? "", presetChoices(catalog), { "aria-label": "Default approval preset" });
      const team = teamEditor(value.team, catalog);
      const background = backgroundEditor(value.background);
      const tagList = tagsField("toolset", isNew ? null : name, isNew ? [] : (tags.byName?.[name] ?? []), { error: tags.error });
      const delegation = [
        fieldGroup("Delegates", delegates.shown, { hint: hint("Aliases and combos this toolset may hand work to.") }),
        team.node,
        background.node,
      ];
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        sections: [
          field("Description", description),
          formSection({ title: "Contents", fields: [
            fieldGroup("Prompts, in order", prompts.shown, { hint: hint("Appended to the system prompt in this order.") }),
            fieldGroup("Skills", skills.shown),
            fieldGroup("MCP servers", mcps.shown),
          ] }),
          formSection({ title: "Approval", fields: [
            field("Default approval preset", approval, { hint: hint("The preset a compose alias starts from when it does not choose one.") }),
          ] }),
          formSection({ title: "Delegation", fields: value.delegates?.length || value.team || value.background ? delegation : [
            el("details", {}, el("summary", {}, "Lets this toolset hand work to other aliases"), delegation),
          ] }),
          el("details", {}, el("summary", {}, "Advanced"),
            field("Skills mode", skillsMode, { hint: hint("How skills reach the agent.") }), tagList.node),
          isNew ? null : usedBySection(composeUsers(catalog, "toolset", name), { singular: "toolset", who: "compose alias" }),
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
            team: team.read(),
            background: background.read(),
          }));
          await tagList.save(target);
          return isNew ? { hash: toolsetHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
