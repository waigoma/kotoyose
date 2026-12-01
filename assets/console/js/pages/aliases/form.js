// Aliases: the editor controls, grouped in sections. Each control is `{ key, node, read, omit? }`; `read()` gives the
// value saved under `key`.

import { el } from "../../core/dom.js";
import { checkbox, field, formSection, orderedCheckGroup, selectInput, textInput } from "../../components/form.js";
import { pathField } from "../../components/path-picker.js";
import { pathListEditor } from "../../components/path-list-editor.js";

export const REASONING_EFFORTS = ["", "none", "minimal", "low", "medium", "high", "xhigh"];
export const SURFACES = ["read", "write", "full"];
export const APPROVALS = ["auto", "client"];
export const SKILLS_MODES = ["index", "inline"];

const LABELS = {
  "": "Default (provider decides)",
  local: "local (this host)",
  isolated: "isolated (sandboxed on this host)",
  read: "read (inspect only)",
  write: "write (edit files)",
  full: "full (unrestricted tools)",
  auto: "auto (decide automatically)",
  client: "client (caller approves each action)",
  index: "Index (name, description, path; agent reads on demand)",
  inline: "Inline (inject SKILL.md body)",
};

function hint(text) {
  return el("span", { class: "hint" }, text);
}

function selectControl(key, title, value, choices, helpText, { nullable = false } = {}) {
  const options = choices.map((item) => ({ value: item, label: LABELS[item] ?? item }));
  const input = selectInput(value, options, { "aria-label": title });
  return { key, node: field(title, input, { hint: helpText ? hint(helpText) : null }), read: () => (nullable && !input.value ? null : input.value) };
}

function textControl(key, title, value, { required = false, nullable = false, number = false, helpText = null, placeholder = null } = {}) {
  const input = textInput(value ?? "", { required, type: number ? "number" : "text", min: number ? 0 : null, placeholder, "aria-label": title }, { mono: !number });
  return { key, node: field(title, input, { hint: helpText ? hint(helpText) : null }), read: () => {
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

function section(title, description, controls) {
  return [
    { key: `_${title}`, omit: () => true, read: () => null, node: formSection({ title, description, fields: controls.map((control) => control.node) }) },
    ...controls,
  ];
}

/**
 * Sections: Model & connection / Execution / Library / Advanced. The returned list holds one wrapper control per
 * section (`omit`ted when saving) followed by the real controls, so the caller can append wrappers only.
 * @returns {{ sections: Node[], controls: object[] }}
 */
export function aliasControls(value, config, children = []) {
  const connections = Object.keys(config.connections || {});
  const places = ["local", "isolated", ...children.map((child) => `child:${child.name}`)];
  const names = (key) => Object.keys(config[key] || {});
  const groups = [
    ["Model & connection", "Which model answers, and through which connection.", [
      selectControl("connection", "Connection", value.connection || connections[0] || "", connections, "Credentials and provider used for requests."),
      textControl("model", "Model", value.model, { required: true, helpText: "Model id as the provider names it." }),
      textControl("description", "Description", value.description, { nullable: true, helpText: "Shown in lists and model pickers." }),
      selectControl("reasoning_effort", "Reasoning effort", value.reasoning_effort || "", REASONING_EFFORTS, "How much the model thinks before answering. Providers that do not support it ignore it.",
        { nullable: true }),
    ]],
    ["Execution", "Where the agent runs and what it may touch.", [
      selectControl("place", "Place", value.place || "local", places, "local runs on this host, isolated in a sandbox, child:<name> on an enrolled child."),
      selectControl("surface", "Surface", value.surface || "read", SURFACES, "The most the agent may do: read, write files, or use every tool."),
      selectControl("approval", "Approval", value.approval || "auto", APPROVALS, "client asks the caller before each action."),
      pathControl("cwd", "Working directory", value.cwd, "Default folder for the agent. Empty uses the place's default."),
      toggleControl("allow_cwd_override", "Allow callers to choose the working directory", value.allow_cwd_override, "When on, a request may set its own folder within the allowed roots."),
      pathListControl("cwd_allowed_roots", "Allowed roots", value.cwd_allowed_roots, "Callers may only pick a working directory under these folders."),
    ]],
    ["Library", "Prompts, skills, tools and helpers attached to this alias.", [
      referenceControl("prompts", "Prompts", value.prompts, names("prompts"), "Appended to the system prompt in this order. Use ↑ ↓ to change it."),
      referenceControl("skills", "Skills", value.skills, names("skills"), "Skills the agent can use."),
      selectControl("skills_mode", "Skills mode", value.skills_mode || "index", SKILLS_MODES,
        "How skills reach the agent. Index lists them and lets the agent read what it needs; Inline puts every SKILL.md in the prompt. Drivers that cannot read files always use Inline."),
      referenceControl("mcps", "MCP servers", value.mcps, names("mcps"), "Tools exposed to the agent through MCP."),
      referenceControl("delegates", "Delegates", value.delegates, [...names("aliases"), ...names("pools")], "Aliases and combos this agent may hand work to."),
    ]],
    ["Advanced", "Limits and special behaviour.", [
      textControl("timeout_seconds", "Timeout (seconds)", value.timeout_seconds, { number: true, nullable: true, helpText: "Empty uses the default limit." }),
      textControl("fixed_conversation_key", "Fixed conversation key", value.fixed_conversation_key, { nullable: true, helpText: "Reuse one conversation for every request to this alias." }),
      toggleControl("bare", "Bare mode", value.bare, "Skip the CLI's own configuration and instructions."),
    ]],
  ];
  const all = groups.flatMap(([title, description, controls]) => section(title, description, controls));
  return { sections: all.filter((control) => control.omit).map((control) => control.node), controls: all.filter((control) => !control.omit) };
}
