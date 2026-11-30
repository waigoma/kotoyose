import { api } from "../../core/api.js";
import { resourcePage, textField, choiceField, boolField, refsField, jsonField } from "../../components/resource-page.js";
export const aliasHash = (name) => `#/aliases/${encodeURIComponent(name)}`;
export async function renderAliases(main, context) {
  let children = [];
  try { children = (await api.children()).children || []; } catch { /* Local aliases remain editable. */ }
  if (!main.isConnected) return;
  resourcePage(main, context, { key: "aliases", title: "Aliases",
    // Copy and dense rows kept as they were; Phase 3 of the console overhaul rewrites this page.
    subtitle: "Native v2 definitions", newLabel: "New Aliases", inlineRows: true,
    put: api.putAlias, remove: api.deleteAlias,
    defaults: { place: "local", surface: "read", approval: "auto" },
    fields: (value, config) => [
      choiceField("connection", value.connection || Object.keys(config.connections || {})[0] || "", Object.keys(config.connections || {})),
      textField("model", value.model, { required: true }), textField("description", value.description, { nullable: true }),
      choiceField("place", value.place || "local", ["local", "isolated", ...children.map((child) => `child:${child.name}`)]),
      choiceField("surface", value.surface || "read", ["read", "write", "full"]),
      choiceField("approval", value.approval || "auto", ["auto", "client"]),
      textField("cwd", value.cwd, { path: true, nullable: true }), boolField("allow_cwd_override", value.allow_cwd_override),
      jsonField("cwd_allowed_roots", value.cwd_allowed_roots || []),
      textField("reasoning_effort", value.reasoning_effort, { nullable: true }),
      textField("timeout_seconds", value.timeout_seconds, { number: true, nullable: true }),
      textField("fixed_conversation_key", value.fixed_conversation_key, { nullable: true }),
      ...["mcps", "prompts", "skills"].map((key) => refsField(key, value[key], Object.keys(config[key] || {}))),
      refsField("delegates", value.delegates, [...Object.keys(config.aliases || {}), ...Object.keys(config.pools || {})]),
      boolField("bare", value.bare),
    ],
  });
}
