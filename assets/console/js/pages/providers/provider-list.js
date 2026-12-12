import { el, preservingFocus } from "../../core/dom.js";
import { keepScrollPosition } from "../../core/scroll-memory.js";
import { compactRow } from "../../components/list.js";
import { providerHash } from "../../components/provider-connections.js";
import { emptyState } from "../../components/states.js";
import { PROVIDER_GROUPS, providerGroup, providerTone } from "./providers-model.js";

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
  const restoreScroll = keepScrollPosition(node, "list:providers");
  let entries = [];
  let shown;
  let groups = [];
  function draw() {
    const query = searchQuery.trim().toLowerCase();
    const visible = entries.filter((entry) => [entry.product, entry.vendor, ...entry.connections.map((conn) => conn.id)]
      .some((text) => text.toLowerCase().includes(query)));
    const nextGroups = PROVIDER_GROUPS.map((group) => ({
      ...group,
      rows: visible.filter((entry) => providerGroup(entry) === group.key).map((entry) => ({
        id: entry.id, product: entry.product, vendor: entry.vendor,
        count: entry.connections.length, tone: providerTone(entry),
      })),
    })).filter((group) => group.rows.length);
    const signature = JSON.stringify(nextGroups);
    if (shown === signature) return;
    shown = signature;
    groups = nextGroups;
    const sections = groups.map(({ label, rows }) => {
      const links = rows.map(({ id, product, vendor, count, tone }) => compactRow({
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
    /** Return the list to where it was before the page was drawn again; call once it is on the page. */
    restoreScroll,
    first: () => groups[0]?.rows[0]?.id,
    neighbour(id, direction) {
      const group = groups.find(({ rows }) => rows.some((row) => row.id === id));
      if (!group) return;
      const index = group.rows.findIndex((row) => row.id === id);
      return group.rows[index + direction]?.id;
    },
  };
}
