// Aliases: the editor in two forms. Flat sets the connection, model and execution directly; Compose from parts picks an
// model, a toolset and a named place from the library. Each control is `{ key, node, read, modes }`; `modes` says the
// forms it shows in. The choices come from the catalog; a value the catalog does not list stays selectable.

import { el } from "../../core/dom.js";
import { checkbox, field, fieldGroup, formSection, orderedCheckGroup, segmentedControl, selectInput, setSelectChoices, textInput } from "../../components/form.js";
import { pathField } from "../../components/path-picker.js";
import { pathListEditor } from "../../components/path-list-editor.js";
import { SKILLS_MODES, SKILLS_MODE_LABELS } from "../../core/skills-modes.js";
import { presetChoices } from "../library-components/component-model.js";
import { modelChoices, modelEffortInput } from "../../components/model-label.js";
import { ALIAS_FORMS, aliasFormOf, composeAliasBody, flatAliasBody } from "./alias-model.js";

const FLAT = Object.freeze(["flat"]);
const COMPOSE = Object.freeze(["compose"]);
const BOTH = Object.freeze(["flat", "compose"]);

const LABELS = {
  "": "Default (provider decides)",
  local: "local (this host)",
  isolated: "isolated (sandboxed on this host)",
  read: "read (inspect only)",
  write: "write (edit files)",
  full: "full (unrestricted tools)",
  auto: "auto (decide automatically)",
  client: "client (caller approves each action)",
  ...SKILLS_MODE_LABELS,
};

function hint(text) {
  return el("span", { class: "hint" }, text);
}

function withModes(modes, control) {
  return { ...control, modes };
}

function selectControl(key, title, value, choices, helpText, { nullable = false } = {}) {
  const input = selectInput(value, optionsOf(choices), { "aria-label": title });
  return { key, input, node: field(title, input, { hint: helpText ? hint(helpText) : null }), read: () => (nullable && !input.value ? null : input.value) };
}

/** Select options for a list of plain choices, labelled like the rest of the form. */
const optionsOf = (choices) => choices.map((item) => ({ value: item, label: LABELS[item] ?? item }));

/** A select of `{ value, label }` choices. Its "Default" choice (empty) reads as `undefined`: the key is not saved. */
function presetControl(key, title, aria, value, catalog, helpText) {
  const input = selectInput(value ?? "", presetChoices(catalog), { "aria-label": aria });
  return { key, node: field(title, input, { hint: hint(helpText) }), read: () => input.value || undefined };
}

function textControl(key, title, value, { required = false, nullable = false, number = false, helpText = null, placeholder = null } = {}) {
  const input = textInput(value ?? "", { required, type: number ? "number" : "text", min: number ? 0 : null, placeholder, "aria-label": title }, { mono: !number });
  return { key, input, required, node: field(title, input, { hint: helpText ? hint(helpText) : null }), read: () => {
    const raw = input.value.trim();
    if (!raw && nullable) return null;
    return number ? Number(raw) : raw;
  } };
}

function toggleControl(key, title, value, helpText) {
  const input = checkbox(value, { "aria-label": title });
  return { key, node: el("div", { class: "field" }, el("label", {}, input, " ", title), hint(helpText)), read: () => input.checked };
}

function pathControl(key, title, value, helpText) {
  const input = textInput(value ?? "", { placeholder: "/path/to/project" });
  return { key, node: pathField(title, input, { directories: true, hint: hint(helpText) }), read: () => input.value.trim() || null };
}

function pathListControl(key, title, value, helpText) {
  const input = pathListEditor({
    value, itemLabel: "Allowed root", placeholder: "/path/to/workspace", addLabel: "Add root", emptyText: "No roots.",
  });
  return { key, node: el("div", { class: "field", role: "group", "aria-label": title },
    el("span", { class: "field-label" }, title), input.node, hint(helpText)), read: input.read };
}

/** Names from another collection, kept in the saved order (prompts are concatenated in it) and reorderable. */
function referenceControl(key, title, value, names, helpText) {
  const input = orderedCheckGroup({ options: names, value, names: true });
  const body = names.length || (value || []).length ? input.node : hint("Nothing defined yet.");
  return { key, node: el("div", { class: "field", role: "group", "aria-label": title },
    el("span", { class: "field-label" }, title), body, hint(helpText)), read: input.read };
}

/**
 * The editor for an alias: the form switch, then the sections of each form. Sections show only the controls of the
 * form in use; the controls shared by both forms keep their values when the form changes.
 * @param {object} value the saved alias (`{}` for a new one)
 * @param {object} options
 * @param {object} [options.config] the configuration payload (connections, prompts, skills, mcps, aliases, pools)
 * @param {Array<{name: string}>} [options.children] enrolled Children, for the flat form's place choices
 * @param {object|null} [options.catalog] the component catalog; null when it failed to load
 * @returns {{ sections: Node[], body: () => object }} `body()` is the PUT body of the form in use
 */
export function aliasForm(value, { config = {}, children = [], catalog = null } = {}) {
  const connections = Object.keys(config.connections || {});
  const places = ["local", "isolated", ...children.map((child) => `child:${child.name}`)];
  const names = (key) => Object.keys(config[key] || {});
  const effortsOf = (connection) => ["", ...(catalog?.effort_steps?.[config.connections?.[connection]?.driver] || [])];
  // A saved effort the connection's driver does not offer stays selectable, labelled with the driver that lacks it.
  const staleEffort = (connection) => ({ staleLabel: (value) => `${value} (not offered by ${config.connections?.[connection]?.driver ?? "this connection"})` });
  const effortControl = (value, connection, helpText) => {
    const input = selectInput(value, optionsOf(effortsOf(connection)), { "aria-label": "Reasoning effort" }, staleEffort(connection));
    return { key: "reasoning_effort", input, node: field("Reasoning effort", input, { hint: hint(helpText) }), read: () => input.value || null };
  };
  const compose = value.compose || {};
  const toolsetChoices = [{ value: "", label: "None" }, ...(catalog?.toolsets || []).map((toolset) => toolset.name)];
  const namedPlaces = (catalog?.places || []).map((place) => place.name);

  let current = aliasFormOf(value);
  const connectionValue = value.connection || connections[0] || "";
  const modelInput = selectInput(compose.model, modelChoices(catalog), { "aria-label": "Model" });
  const composeEffortInput = modelEffortInput(catalog, modelInput, compose.effort);
  const toolsetInput = selectInput(compose.toolset ?? "", toolsetChoices, { "aria-label": "Toolset" });
  const placeInput = selectInput(compose.place, namedPlaces, { "aria-label": "Named place" });
  const composeApprovalInput = selectInput(compose.approval ?? "", presetChoices(catalog), { "aria-label": "Compose approval preset" });
  const composeRows = [
    withModes(COMPOSE, { key: "model", node: field("Model", modelInput), read: () => modelInput.value }),
    withModes(COMPOSE, { key: "effort", node: field("Effort", composeEffortInput), read: () => composeEffortInput.value }),
    withModes(COMPOSE, { key: "toolset", node: field("Toolset", toolsetInput, { hint: hint("Prompts, tools and skills this alias brings. None brings nothing.") }), read: () => toolsetInput.value }),
    withModes(COMPOSE, { key: "named_place", node: field("Place", placeInput, { hint: hint("A named place from Places: where the work runs and which folders it may use.") }), read: () => placeInput.value }),
    withModes(COMPOSE, { key: "compose_approval", node: field("Approval preset", composeApprovalInput, { hint: hint("Empty uses the toolset's preset, or the server's default.") }), read: () => composeApprovalInput.value || null }),
  ];

  const groups = [
    ["Details", "Shown in lists and model pickers.", [
      withModes(BOTH, textControl("description", "Description", value.description, { nullable: true })),
    ]],
    ["Compose from parts", "A model or combo, a toolset and a named place from the library. Saving in this form replaces the flat settings.", composeRows],
    ["Model & connection", "Which model answers, and through which connection.", [
      withModes(FLAT, selectControl("connection", "Connection", connectionValue, connections, "Credentials and provider used for requests.")),
      withModes(FLAT, textControl("model", "Model", value.model, { required: true, helpText: "Model id as the provider names it." })),
      withModes(FLAT, effortControl(value.reasoning_effort || "", connectionValue, "How much the model thinks before answering. Providers that do not support it ignore it.")),
    ]],
    ["Execution", "Where the agent runs and what it may touch.", [
      withModes(FLAT, selectControl("place", "Place", value.place || "local", places, "local runs on this host, isolated in a sandbox, child:<name> on an enrolled child.")),
      withModes(FLAT, selectControl("surface", "Surface", value.surface || "read", catalog?.surfaces || [], "The most the agent may do: read, write files, or use every tool.")),
      withModes(FLAT, selectControl("approval", "Approval", value.approval || "auto", catalog?.approval_modes || [], "client asks the caller before each action.")),
      withModes(FLAT, presetControl("approval_preset", "Approval preset", "Approval preset", value.approval_preset, catalog,
        "When set, the preset replaces Surface and Approval.")),
      withModes(FLAT, pathControl("cwd", "Working directory", value.cwd, "Default folder for the agent. Empty uses the place's default.")),
      withModes(FLAT, toggleControl("allow_cwd_override", "Allow callers to choose the working directory", value.allow_cwd_override, "When on, a request may set its own folder within the allowed roots.")),
      withModes(FLAT, pathListControl("cwd_allowed_roots", "Allowed roots", value.cwd_allowed_roots, "Callers may only pick a working directory under these folders.")),
    ]],
    ["Library", "Prompts, skills, tools and helpers attached to this alias.", [
      withModes(FLAT, referenceControl("prompts", "Prompts", value.prompts, names("prompts"), "Appended to the system prompt in this order. Use ↑ ↓ to change it.")),
      withModes(FLAT, referenceControl("skills", "Skills", value.skills, names("skills"), "Skills the agent can use.")),
      withModes(FLAT, selectControl("skills_mode", "Skills mode", value.skills_mode || "index", SKILLS_MODES,
        "How skills reach the agent. Index lists them and lets the agent read what it needs; Inline puts every SKILL.md in the prompt. Drivers that cannot read files always use Inline.")),
      withModes(FLAT, referenceControl("mcps", "MCP servers", value.mcps, names("mcps"), "Tools exposed to the agent through MCP.")),
      withModes(FLAT, referenceControl("delegates", "Delegates", value.delegates, [...names("aliases"), ...names("pools")], "Aliases and combos this agent may hand work to.")),
    ]],
    ["Advanced", "Limits and special behaviour.", [
      withModes(BOTH, textControl("timeout_seconds", "Timeout (seconds)", value.timeout_seconds, { number: true, nullable: true, helpText: "Empty uses the default limit." })),
      withModes(BOTH, textControl("fixed_conversation_key", "Fixed conversation key", value.fixed_conversation_key, { nullable: true, helpText: "Reuse one conversation for every request to this alias." })),
      withModes(FLAT, toggleControl("bare", "Bare mode", value.bare, "Skip the CLI's own configuration and instructions.")),
    ]],
  ];

  const sections = groups.map(([title, description, controls]) => ({
    node: formSection({ title, description, fields: controls.map((control) => control.node) }),
    controls,
  }));
  const controls = groups.flatMap(([, , group]) => group);
  const byKey = (key) => controls.find((control) => control.key === key);

  const showForm = (mode) => {
    for (const control of controls) {
      const shown = control.modes.includes(mode);
      control.node.hidden = !shown;
      // A hidden control must not block the browser's own validation: required follows the form in use.
      if (control.required) {
        if (shown) control.input.setAttribute("required", "");
        else control.input.removeAttribute("required");
      }
    }
    for (const section of sections) section.node.hidden = !section.controls.some((control) => control.modes.includes(mode));
  };
  const formSwitch = segmentedControl({
    label: "Alias form", options: ALIAS_FORMS, value: current,
    onChange: (mode) => { current = mode; showForm(mode); },
  });
  showForm(current);

  const body = () => {
    if (current === "compose") {
      return composeAliasBody({
        model: byKey("model").read(),
        effort: byKey("effort").read(),
        place: byKey("named_place").read(),
        toolset: byKey("toolset").read(),
        approval: byKey("compose_approval").read(),
        description: byKey("description").read(),
        timeout_seconds: byKey("timeout_seconds").read(),
        fixed_conversation_key: byKey("fixed_conversation_key").read(),
      });
    }
    return flatAliasBody(controls.filter((control) => control.modes.includes("flat")).map((control) => [control.key, control.read()]));
  };

  const connectionInput = byKey("connection").input;
  const effortInput = byKey("reasoning_effort").input;
  connectionInput.addEventListener("change", () => setSelectChoices(effortInput, optionsOf(effortsOf(connectionInput.value)), staleEffort(connectionInput.value)));

  const switchField = fieldGroup("Form", formSwitch, { hint: hint("Flat sets the connection and model directly. Compose from parts uses the library.") });
  return { sections: [switchField, ...sections.map((section) => section.node)], body };
}
