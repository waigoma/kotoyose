import { el, preservingFocus } from "../../core/dom.js";
import { compactRow } from "../../components/list.js";
import { providerHash } from "../../components/provider-connections.js";
import { emptyState } from "../../components/states.js";
import { PROVIDER_GROUPS, providerGroup } from "./providers-model.js";

let searchQuery = "";

export function providerList(selected) {
  const list = el("div", { class: "entity-list" });
  const search = el("input", {
    class: "input entity-search", type: "search", value: searchQuery, "aria-label": "Search Providers",
    placeholder: "Search providers…",
    oninput: () => { searchQuery = search.value; draw(); },
  });
  const node = el("nav", { class: "entity-list-pane", "aria-label": "Providers list" }, search, list,
    el("a", { class: "btn btn-sm provider-add", href: "#/providers/custom/new" }, "+ Custom provider"));
  let entries = [];
  let shown;
  let first;
  function draw() {
    const query = searchQuery.trim().toLowerCase();
    const visible = entries.filter((entry) => [entry.product, entry.vendor, ...entry.connections.map((conn) => conn.id)]
      .some((text) => text.toLowerCase().includes(query)));
    const groups = PROVIDER_GROUPS.map((group) => ({
      ...group,
      rows: visible.filter((entry) => providerGroup(entry) === group.key).map(({ id, product, vendor, connections }) =>
        ({ id, product, vendor, count: connections.length })),
    })).filter((group) => group.rows.length);
    const signature = JSON.stringify(groups);
    if (shown === signature) return;
    shown = signature;
    first = groups[0]?.rows[0]?.id;
    const sections = groups.map(({ label, tone, rows }) => {
      const links = rows.map(({ id, product, vendor, count }) => compactRow({
        title: el("span", { class: "provider-title" }, product, vendor && el("span", { class: "provider-vendor" }, vendor)),
        href: providerHash(id), selected: id === selected, dot: { tone, label },
        aside: el("span", { "aria-label": `${count} ${count === 1 ? "connection" : "connections"}` }, String(count)),
      }));
      return el("section", { class: "tag-group", "aria-label": label },
        el("h3", { class: "sub-title group-title" }, label),
        el("div", { class: "rows" }, links));
    });
    preservingFocus(list, () => list.replaceChildren(...(sections.length ? sections : [emptyState("No matches.")])));
  }
  return {
    node,
    update(next) { entries = next; draw(); },
    first: () => first,
  };
}
