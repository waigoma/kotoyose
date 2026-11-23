// Host catalog of data declarations. Names are text nodes, never HTML.

import { api } from "./api.js";
import { el } from "./dom.js";
import { declarationSummary } from "./provider-declaration-view.js";

export { declarationSummary };

export function renderDeclarationCatalog(catalog, { onRemove } = {}) {
  const rows = (catalog && catalog.declarations) || [];
  const list = el("div", { class: "form" });
  if (catalog && catalog.error) {
    list.append(el("p", { class: "error", role: "alert" }, catalog.error));
  }
  if (!rows.length) {
    list.append(el("p", { class: "hint" }, "No data declarations are loaded."));
  }
  for (const row of rows) {
    const summary = declarationSummary(row);
    const commands = el("ul");
    for (const command of summary.commands) commands.append(el("li", {}, command));
    const artifacts = el("ul");
    for (const artifact of summary.artifacts) artifacts.append(el("li", {}, artifact));
    list.append(el("article", { class: "card" },
      el("div", { class: "card-body form" },
        el("h3", {}, summary.title),
        el("p", {}, summary.publisher),
        el("p", { class: "hint" }, summary.sha256),
        el("h4", {}, "Commands"),
        commands,
        el("h4", {}, "Artifacts"),
        artifacts,
        onRemove ? el("button", {
          class: "btn btn-sm", type: "button",
          onclick: () => onRemove(row.id),
        }, "Remove") : null)));
  }
  return list;
}

export function mountDeclarationCatalog(parent, catalog) {
  const file = el("input", { type: "file", accept: "application/json,.json" });
  const message = el("p", { role: "status" });
  const upload = el("button", { class: "btn btn-sm", type: "button" }, "Upload declaration");
  upload.addEventListener("click", async () => {
    const selected = file.files && file.files[0];
    if (!selected) {
      message.textContent = "Choose a JSON declaration first.";
      return;
    }
    try {
      const next = await api.uploadProviderDeclaration(new Uint8Array(await selected.arrayBuffer()));
      message.textContent = "Declaration uploaded.";
      parent.replaceChildren(mountDeclarationCatalog(parent, next));
    } catch (error) {
      message.textContent = error.message || "Upload failed.";
    }
  });
  const catalogView = renderDeclarationCatalog(catalog, {
    onRemove: async (id) => {
      try {
        const next = await api.deleteProviderDeclaration(id);
        message.textContent = "Declaration removed.";
        parent.replaceChildren(mountDeclarationCatalog(parent, next));
      } catch (error) {
        message.textContent = error.message || "Remove failed.";
      }
    },
  });
  const card = el("section", { class: "card", id: "data-declarations" },
    el("div", { class: "card-head" }, el("h2", { class: "card-title" }, "Data declarations")),
    el("div", { class: "card-body form" },
      el("p", { class: "hint" }, "Upload a kotoyose.provider-data/1 JSON file. Built-in providers are never replaced."),
      file, upload, message, catalogView));
  return card;
}
