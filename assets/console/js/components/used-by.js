// "Used by": the aliases that refer to a library entry (prompt, skill, MCP server), linked to their editors.

import { encodeSegment } from "../core/api.js";
import { el } from "../core/dom.js";
import { usageByRef } from "../core/references.js";
import { formSection } from "./form.js";
import { attachmentTags } from "./list.js";

/**
 * The "Used by" section for a known list of alias names.
 * @param {string[]} aliases
 * @param {object} options
 * @param {string} options.singular what the entry is ("prompt", "server"), for the empty line
 * @param {string} [options.who] what refers to it ("alias", "compose alias")
 * @param {string|null} [options.usageHint] an extra line under the list
 */
export function usedBySection(aliases, { singular, who = "alias", usageHint = null }) {
  return formSection({
    title: "Used by",
    actions: el("span", { class: "mono small muted" }, String(aliases.length)),
    fields: [
      aliases.length
        ? attachmentTags(aliases, (alias) => `#/aliases/${encodeSegment(alias)}`)
        : el("p", { class: "hint" }, `No ${who} uses this ${singular} yet.`),
      usageHint ? el("p", { class: "hint" }, usageHint) : null,
    ],
  });
}

/**
 * @param {object} config the admin configuration
 * @param {"prompts"|"skills"|"mcps"} kind the alias field that holds the references
 * @param {string} name
 * @param {object} options
 * @param {string} options.singular what `name` is ("prompt", "server"), for the empty line
 * @param {string|null} [options.usageHint] an extra line under the list
 */
export function usageSection(config, kind, name, { singular, usageHint = null }) {
  return usedBySection(usageByRef(config, kind).get(name)?.models || [], { singular, usageHint });
}
