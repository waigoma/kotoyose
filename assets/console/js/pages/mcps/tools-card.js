// Searchable read-only tool list for the current MCP connection status.

import { el } from "../../core/dom.js";
import { textInput } from "../../components/form.js";
import { mcpState } from "./status.js";

// Without search text the card lists this many tools; the toggle shows the rest.
const PREVIEW_ROWS = 10;

/** Render cached or freshly checked tools and refresh the card when the status changes. */
export function toolsCard({ name, getStatus, onCheck }) {
  const count = el("span", { class: "hint" });
  const search = textInput("", { "aria-label": "Search tools", placeholder: "Search tools…" }, { mono: false });
  const rows = el("div", { class: "mcp-tool-list" });
  const message = el("div", { class: "row-status", role: "status" });
  const check = el("button", { class: "btn btn-sm", type: "button", onclick: onCheck });
  let showAll = false;
  const toggle = el("button", { class: "btn btn-sm", type: "button", "aria-expanded": "false", onclick: () => {
    showAll = !showAll;
    redraw();
  } });
  const node = el("section", { class: "sub-section probe-box", "aria-label": name ? `Tools for ${name}` : "Tools" },
    el("div", { class: "sub-head" }, el("h3", { class: "sub-title" }, "Tools"), count),
    search, message, rows, toggle);

  function redraw() {
    const status = getStatus();
    const checking = status?.state === "checking";
    const connected = status?.state === "connected";
    const tools = Array.isArray(status?.tools) ? status.tools : null;
    const total = status?.tool_count ?? tools?.length;
    const failed = !connected && Boolean(mcpState(status).tone);
    count.textContent = connected && total != null ? `${total} ${total === 1 ? "tool" : "tools"}` : "";
    search.hidden = !connected || !tools?.length;
    message.hidden = connected && tools !== null;
    if (message.hidden) message.replaceChildren();
    else if (checking) message.replaceChildren("Checking…");
    else {
      check.textContent = failed ? "Try again" : "Check";
      message.replaceChildren(failed ? status.error || "Check failed" : "Check to load tools", check);
    }

    const query = search.value.trim().toLowerCase();
    const matches = connected ? (tools || []).filter(({ name, description }) =>
      [name, description].some((value) => value?.toLowerCase().includes(query))) : [];
    // A search shows every match; without one the first rows, or all of them after the toggle.
    const searching = query !== "";
    const limited = !searching && !showAll && matches.length > PREVIEW_ROWS;
    const shown = limited ? matches.slice(0, PREVIEW_ROWS) : matches;
    rows.replaceChildren(...shown.map(({ name, description }) =>
      el("div", { class: "settings-item-row" },
        el("div", {}, el("span", { class: "mono" }, name),
          description ? el("span", { class: "settings-item-description" }, description) : null))));
    const all = tools?.length ?? 0;
    toggle.hidden = searching || all <= PREVIEW_ROWS;
    toggle.textContent = showAll ? "Show fewer" : `Show all ${all} tools`;
    toggle.setAttribute("aria-expanded", String(showAll));
  }
  search.addEventListener("input", (event) => {
    event.stopPropagation?.();
    redraw();
  });
  search.addEventListener("change", (event) => event.stopPropagation?.());
  search.addEventListener("keydown", (event) => {
    if (event.key === "Enter") event.preventDefault();
  });
  redraw();
  return { node, redraw };
}
