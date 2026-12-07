// Toolsets: edit the resources, approval and delegation limits a compose alias brings.

import { modelChoices } from "../../components/model-label.js";
import { api } from "../../core/api.js";
import { SKILLS_MODES, SKILLS_MODE_SHORT_LABELS } from "../../core/skills-modes.js";
import { el } from "../../core/dom.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { segmentedControl, textInput } from "../../components/form.js";
import { itemList, propertyRows } from "../../components/settings-parts.js";
import { loadTags, tagChips } from "../../components/tags-field.js";
import { APPROVAL_NAMES } from "../chat/selection/selection-model.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import { TEAM_COMPONENTS, composeUsers, presetChoices, toolsetBody } from "../library-components/component-model.js";

const REFERENCES = [
  { key: "prompts", kind: "prompt", title: "Prompts", unit: "prompt", ordered: true, note: "joined in this order" },
  { key: "skills", kind: "skill", title: "Skills", unit: "skill" },
  { key: "mcps", kind: "mcp", title: "MCP servers", unit: "MCP server" },
  { key: "delegates", kind: "alias", title: "Hands work to", unit: "alias", units: "aliases" },
];
const SKILLS_LABEL = "Skills reach it as";
const SKILLS_CHOICES = SKILLS_MODES.map((value) => ({ value, label: SKILLS_MODE_SHORT_LABELS[value] }));
const TEAM_LISTS = {
  models: { title: "Models", unit: "model" },
  toolsets: { title: "Toolsets", unit: "toolset" },
  places: { title: "Places", unit: "place" },
};

/** Link to a named toolset editor. */
export const toolsetHash = (name) => entityHash("toolsets", name);

function segmentedField(label, options, initial) {
  let value = initial;
  const node = segmentedControl({ label, options, value, size: "sm", onChange: (next) => {
    value = next;
    node.dispatchEvent(new Event("change", { bubbles: true }));
  } });
  return { node, read: () => value };
}

function approvalField(label, options, value) {
  const choices = options.some((option) => option.value === value)
    ? options
    : [...options, { value, label: value }];
  return segmentedField(label, choices, value);
}

function teamEditor(team, catalog, tags, approvals) {
  const label = "Let it set up new children";
  let enabled = Boolean(team);
  const components = TEAM_COMPONENTS.map(([key]) => {
    const { title, unit } = TEAM_LISTS[key];
    const options = key === "models"
      ? modelChoices(catalog)
      : (catalog?.[key] || []).map(({ name, description }) => ({
        value: name, label: name, description, tag: tags?.[unit]?.[name]?.[0],
      }));
    // Team checkboxes used to serialize in catalog order, with stale entries last.
    const order = [...new Set([...options.map(({ value }) => value), ...(team?.[key] || [])])];
    const selected = new Set(team?.[key] || []);
    const list = itemList({ title, unit, items: order.filter((name) => selected.has(name)), options });
    return { key, node: list.node, read: () => {
      const picked = new Set(list.read());
      return order.filter((name) => picked.has(name));
    } };
  });
  const maxApproval = approvalField("Approval up to", approvals, team?.max_approval ?? "");
  const fields = el("div", { class: "toolset-team stack", hidden: !enabled },
    el("p", { class: "hint" }, "A child it sets up may use only these."),
    components.map(({ node }) => node),
    propertyRows([{ label: "Approval up to", control: maxApproval.node }]));
  const toggle = el("button", {
    type: "button", class: "switch", role: "switch", "aria-label": label, "aria-checked": String(enabled),
    onclick: () => {
      enabled = !enabled;
      toggle.setAttribute("aria-checked", String(enabled));
      fields.hidden = !enabled;
      toggle.dispatchEvent(new Event("change", { bubbles: true }));
    },
  });
  return {
    row: { label, control: toggle },
    fields,
    read: () => ({
      enabled,
      ...Object.fromEntries(components.map(({ key, read }) => [key, read()])),
      max_approval: maxApproval.read(),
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
    rows: [
      { label: "Auto-resume when a child finishes", control: el("div", { class: "toolset-number" },
        "up to", autoWake, "times in a row ", el("span", { class: "hint" }, "(0 = off)")) },
      { label: "Children stop after", control: el("div", { class: "toolset-number" }, timeoutMinutes, "min") },
    ],
    read: () => ({ auto_wake: autoWake.value, timeout_minutes: timeoutMinutes.value }),
  };
}

function usedBy(aliases) {
  if (!aliases.length) return null;
  return el("p", { class: "small muted" }, "Used by ",
    aliases.flatMap((alias, index) => [index ? ", " : null, el("a", { href: entityHash("aliases", alias) }, alias)]));
}

/** Render the toolset list and selected editor. */
export async function renderToolsets(main, context) {
  const { config, refresh } = context;
  const [{ catalog, error }, { tags, error: tagsError }] = await Promise.all([loadCatalog(), loadTags()]);
  if (!main.isConnected) return;
  const toolsetTags = tags?.toolset;
  const [defaultApproval, ...presets] = presetChoices(catalog);
  const approvals = [
    { ...defaultApproval, label: "Default", title: defaultApproval.label },
    ...presets.map((option) => ({ ...option, label: APPROVAL_NAMES[option.value] ?? option.label, title: option.label })),
  ];
  await entityPage(main, context, {
    route: "toolsets",
    title: "Toolsets",
    newLabel: "New toolset",
    singular: "toolset",
    items: config.toolsets || {},
    listTitle: "All toolsets",
    emptyText: "No toolsets yet.",
    notices: [catalogNotice(error)],
    tagKind: "toolset",
    tagsByName: toolsetTags,
    row: (name, toolset) => {
      const count = composeUsers(catalog, "toolset", name).length;
      const usage = `${count} ${count === 1 ? "alias" : "aliases"}`;
      return {
        sub: toolset.description || null,
        aside: el("span", { title: `Used by ${usage}` }, usage),
      };
    },
    editor: ({ name, isNew, value }) => {
      const description = textInput(value.description ?? "", { "aria-label": "Description" }, { mono: false });
      const references = REFERENCES.map(({ key, kind, ...list }) => {
        const entries = key === "delegates" ? { ...config.pools, ...config.aliases } : config[key];
        const options = Object.entries(entries || {}).map(([value, entry]) => ({
          value, label: value, description: entry?.description, tag: tags?.[kind]?.[value]?.[0],
        }));
        return { key, ...itemList({ ...list, options, items: [...new Set(value[key] || [])] }) };
      });
      const approval = approvalField("Default approval", approvals, value.approval ?? "");
      const team = teamEditor(value.team, catalog, tags, approvals);
      const background = backgroundEditor(value.background);
      const skillsMode = segmentedField(SKILLS_LABEL, SKILLS_CHOICES, value.skills_mode ?? "index");
      const tagList = tagChips("toolset", isNew ? null : name, isNew ? [] : (toolsetTags?.[name] ?? []), {
        error: tagsError, suggestions: Object.values(toolsetTags || {}).flat(),
      });
      const { form, isDirty, hideHead } = entityForm({
        name: isNew ? null : name,
        layout: "header",
        header: { description, tags: tagList.node, status: isNew ? null : usedBy(composeUsers(catalog, "toolset", name)) },
        sections: [
          propertyRows([{ label: "Default approval", control: approval.node }]),
          references.map(({ node }) => node),
          el("section", { class: "sub-section", "aria-label": "When it hands work off" },
            el("h3", { class: "sub-title" }, "When it hands work off"),
            propertyRows([...background.rows, team.row]), team.fields),
          el("details", { class: "sub-section" }, el("summary", { class: "sub-title" }, "Advanced"),
            propertyRows([{ label: SKILLS_LABEL, control: skillsMode.node }])),
        ],
        notice: context.notice,
        back: "#/toolsets",
        refresh,
        remove: () => api.deleteToolset(name),
        save: async (target) => {
          await api.putToolset(target, toolsetBody({
            description: description.value,
            ...Object.fromEntries(references.map(({ key, read }) => [key, read()])),
            skills_mode: skillsMode.read(),
            approval: approval.read(),
            team: team.read(),
            background: background.read(),
          }));
          await tagList.save(target);
          return isNew ? { hash: toolsetHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty, hideHead };
    },
  });
}
