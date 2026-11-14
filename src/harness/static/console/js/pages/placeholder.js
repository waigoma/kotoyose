// Pages that are not built yet. They point at the legacy admin, which still covers them.

import { el } from "../dom.js";
import { LEGACY_HREF, NAV_GROUPS } from "../nav.js";

function titleOf(key) {
  for (const group of NAV_GROUPS) {
    const item = group.items.find((candidate) => candidate.key === key);
    if (item) return item.label;
  }
  return key;
}

export function renderPlaceholder(main, key) {
  main.append(
    el("header", { class: "page-head" },
      el("h1", { class: "page-title" }, titleOf(key))),
    el("section", { class: "card", "aria-label": "Not built yet" },
      el("div", { class: "card-body stack" },
        el("p", { class: "secondary" }, "Not built yet. Use the legacy admin for this page."),
        el("a", { class: "btn", href: LEGACY_HREF }, "Open Legacy admin"))),
  );
}
