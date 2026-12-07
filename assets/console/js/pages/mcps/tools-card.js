// Searchable read-only tool list for the current MCP connection status.

import { el } from "../../core/dom.js";
import { textInput } from "../../components/form.js";
import { mcpState } from "./status.js";

/** Render cached or freshly checked tools and refresh the card when the status changes. */
export function toolsCard({ name, getStatus, onCheck }) {
  const count = el("span", { class: "hint" });
  const search = textInput("", { "aria-label": "Search tools", placeholder: "Search tools…" }, { mono: false });
  const rows = el("div", { class: "mcp-tool-list" });
  const message = el("div", { class: "row-status", role: "status" });
  const check = el("button", { class: "btn btn-sm", type: "button", onclick: onCheck });
  const node = el("section", { class: "sub-section probe-box", "aria-label": name ? `Tools for ${name}` : "Tools" },
    el("div", { class: "sub-head" }, el("h3", { class: "sub-title" }, "Tools"), count),
    search, message, rows,
    el("p", { class: "hint" }, "Turning single tools off is not available yet."));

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
    rows.replaceChildren(...matches.map(({ name, description }) =>
      el("div", { class: "settings-item-row" },
        el("div", {}, el("span", { class: "mono" }, name),
          description ? el("span", { class: "settings-item-description" }, description) : null))));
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
