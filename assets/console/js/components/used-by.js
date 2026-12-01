// "Used by": the aliases that refer to a library entry (prompt, skill, MCP server), linked to their editors.

import { encodeSegment } from "../core/api.js";
import { el } from "../core/dom.js";
import { usageByRef } from "../core/references.js";
import { formSection } from "./form.js";
import { attachmentTags } from "./list.js";

/**
 * @param {object} config the admin configuration
 * @param {"prompts"|"skills"|"mcps"} kind the alias field that holds the references
 * @param {string} name
 * @param {object} options
 * @param {string} options.singular what `name` is ("prompt", "server"), for the empty line
 * @param {string|null} [options.usageHint] an extra line under the list
 */
export function usageSection(config, kind, name, { singular, usageHint = null }) {
  const aliases = usageByRef(config, kind).get(name)?.models || [];
  return formSection({
    title: "Used by",
    actions: el("span", { class: "mono small muted" }, String(aliases.length)),
    fields: [
      aliases.length
        ? attachmentTags(aliases, (alias) => `#/aliases/${encodeSegment(alias)}`)
        : el("p", { class: "hint" }, `No alias uses this ${singular} yet.`),
      usageHint ? el("p", { class: "hint" }, usageHint) : null,
    ],
  });
}
