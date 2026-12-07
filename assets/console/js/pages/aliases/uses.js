// Alias resource lists and the read-only preview of a selected toolset.

import { el } from "../../core/dom.js";
import { entityHash } from "../../components/entity-page.js";
import { dot } from "../../components/badge.js";

export const ALIAS_REFERENCES = [
  { key: "prompts", title: "Prompts", unit: "prompt", ordered: true, note: "joined in this order" },
  { key: "skills", title: "Skills", unit: "skill" },
  { key: "mcps", title: "MCP servers", unit: "MCP server" },
  { key: "delegates", title: "Hands work to", unit: "delegate" },
];

/** Return the resource records available for a list. */
export function referenceEntries(config, key) {
  return key === "delegates" ? { ...config.aliases, ...config.pools } : config[key] ?? {};
}

function mcpState(status, name) {
  const entry = status.items?.[name];
  const connected = entry?.state === "connected";
  const count = entry?.tool_count;
  const tools = Number.isFinite(count) ? ` · ${count} ${count === 1 ? "tool" : "tools"}` : "";
  const label = connected ? `Connected${tools}` : entry?.state
    ? `Failed${entry.error ? `: ${entry.error}` : ""}` : "Not checked yet";
  return el("span", { class: "state-chip mono small" }, dot(connected ? "positive" : entry?.state ? "negative" : ""), label);
}

/** Render the resources and background limits inherited from the selected toolset. */
export function aliasUses({ toolset, config, mcpStatus }) {
  return el("section", { class: "sub-section" },
    el("h3", { class: "sub-title" }, "What it can use"),
    toolset ? [
      ...ALIAS_REFERENCES.map(({ key, title }) => {
        const entries = referenceEntries(config, key);
        return el("section", { class: "sub-section" },
          el("h4", { class: "sub-title" }, title),
          el("div", { class: "item-list" }, (toolset[key] ?? []).map((name) =>
            el("div", { class: "settings-item-row" },
              el("div", {}, el("span", { class: "mono" }, name),
                entries[name]?.description ? el("div", { class: "settings-item-description" }, entries[name].description) : null),
              key === "mcps" && mcpStatus ? mcpState(mcpStatus, name) : null))));
      }),
      el("section", { class: "sub-section" }, el("h4", { class: "sub-title" }, "Background"),
        el("div", { class: "item-list" },
          el("div", {}, toolset.background?.auto_wake === 0 ? "Auto-resume off" : `Auto-resume up to ${toolset.background?.auto_wake ?? 30} times`),
          el("div", {}, `Children stop after ${toolset.background?.timeout_minutes ?? 60} min`))),
      toolset.name ? el("a", { href: entityHash("toolsets", toolset.name) }, `Edit toolset ${toolset.name} →`) : null,
    ] : el("p", { class: "muted" }, "This alias brings no tools."));
}
