// Shared pieces of the Engines, Toolsets and Places pages: the component catalog (read once per render, a failure is
// shown as a notice), the "Used by" list of compose aliases, and an engine's place matrix with the server's reasons.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { formSection } from "../../components/form.js";
import { attachmentTags, listRow } from "../../components/list.js";
import { notice } from "../../components/states.js";

/** `GET /admin/components/catalog`, or the reason it failed (the page still opens, without catalog data). */
export async function loadCatalog() {
  try {
    return { catalog: await api.componentsCatalog(), error: null };
  } catch (error) {
    return { catalog: null, error: error.message };
  }
}

export function catalogNotice(error) {
  return error ? notice(`Could not load the component catalog: ${error}`) : null;
}

/** "Used by": the compose aliases that refer to this component, each linked to its editor. */
export function usedBySection(names, singular) {
  return formSection({
    title: "Used by",
    actions: el("span", { class: "mono small muted" }, String(names.length)),
    fields: [
      names.length
        ? attachmentTags(names, (alias) => `#/aliases/${encodeSegment(alias)}`)
        : el("p", { class: "hint" }, `No compose alias uses this ${singular} yet.`),
    ],
  });
}

/**
 * An engine's places from the catalog matrix: the connection it would use, or the server's own reason text when it
 * cannot run there (the Console does not restate reasons).
 * @param {object|null} entry the catalog engine, null for an engine that is not saved yet
 */
export function placeMatrixSection(entry) {
  const places = Object.entries(entry?.places || {});
  let body;
  if (!entry) body = el("p", { class: "hint" }, "Saved engines show where they can run.");
  else if (places.length === 0) body = el("p", { class: "hint" }, "No places yet. Create one under Places.");
  else {
    body = el("div", { class: "rows" }, places.map(([place, cell]) => listRow({
      title: place,
      titleMono: true,
      sub: cell.connection ? `via ${cell.connection}` : (cell.error ?? null),
    })));
  }
  return formSection({ title: "Places", description: "Where this engine can run, and through which connection.", fields: [body] });
}
