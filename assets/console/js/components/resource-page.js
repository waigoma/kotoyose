// A config-backed list page with a side-peek editor: Prompts, Skills, MCPs, Aliases, Combos.
// The page supplies the copy and the fields; this module supplies the header, list card, and the save / delete flow.

import { el } from "../core/dom.js";
import { card } from "./card.js";
import { deleteControl } from "./confirm.js";
import { NEW, checkbox, field, pathField, referenceInput, selectInput, textInput, validateName } from "./form.js";
import { listRow } from "./list.js";
import { pageHeader } from "./page.js";
import { createDirtyTracker, openPeek } from "./peek.js";
import { emptyState, errorLine } from "./states.js";

export function itemHash(page, name) {
  return `#/${page}/${encodeURIComponent(name)}`;
}

/**
 * Render the list (and the peek for `#/<page>/<name>` or `#/<page>/new`).
 * `fields(value, config)` returns controls `{ key, node, read, omit? }`; `read()` may throw (e.g. invalid JSON),
 * which is shown in the form and keeps `put` from being called.
 * @param {HTMLElement} main
 * @param {{ config: object, rest: string[], refresh: Function }} context
 * @param {object} options
 * @param {string} options.key config collection (`prompts`, `pools`, …)
 * @param {string} [options.page] route segment when it differs from `key`
 * @param {string} options.title page title, e.g. "Prompts"
 * @param {string} options.subtitle one line on what the page is for
 * @param {string} options.newLabel create action and new-item panel title, e.g. "New prompt"
 * @param {string} [options.listTitle] list card heading
 * @param {string} [options.emptyText]
 * @param {boolean} [options.inlineRows] title and description on one line (dense lists)
 * @param {(value: object) => string} [options.describe] secondary text for a row
 */
export function resourcePage(main, { config, rest, refresh }, {
  key, page = key, title, subtitle, newLabel, listTitle = `All ${title}`, emptyText = "No definitions yet.",
  inlineRows = false, describe = (value) => value.description || value.path || value.model || "",
  fields, put, remove, defaults = {}, extra = null,
}) {
  const entries = config[key] || {};
  const selected = rest[0] || null;
  const isNew = selected === NEW;
  let peek = null;
  if (selected) {
    const value = isNew ? defaults : entries[selected];
    const back = `#/${page}`;
    if (!value) {
      peek = { title: selected, body: errorLine("Not found"), onClose: () => { location.hash = back; } };
    } else {
      const tracker = createDirtyTracker();
      const name = textInput(isNew ? "" : selected, { required: true, disabled: !isNew, "aria-label": "Name" });
      const status = errorLine();
      const controls = fields(value, config);
      const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create" : "Save changes");
      const deletion = isNew ? null : deleteControl({ label: "Delete", onDelete: () => remove(selected), status, backHash: back, onDeleted: () => tracker.markClean(), setBusy: (busy) => { save.disabled = busy; } });
      const form = el("form", { class: "form", onsubmit: async (event) => {
        event.preventDefault();
        if (save.disabled) return;
        const target = validateName(name.value, isNew);
        if (target.error) { status.textContent = target.error; return; }
        save.disabled = true;
        status.textContent = "";
        try {
          const body = Object.fromEntries(controls.filter((control) => !control.omit?.()).map((control) => [control.key, control.read()]));
          await put(target.name, body);
          tracker.markClean();
          if (isNew) location.hash = itemHash(page, target.name);
          else await refresh();
        } catch (error) { status.textContent = error.message; }
        finally { save.disabled = false; }
      } }, field("Name", name), controls.map((control) => control.node), status, el("div", { class: "form-actions" }, deletion, save));
      tracker.attach(form);
      peek = { title: isNew ? newLabel : selected, body: form, onClose: () => { location.hash = back; }, isDirty: tracker.isDirty };
    }
  }
  const names = Object.keys(entries).sort();
  main.append(
    pageHeader({ title, subtitle, actions: el("a", { class: "btn btn-primary", href: itemHash(page, NEW) }, newLabel) }),
    card({
      title: listTitle,
      count: names.length,
      ariaLabel: `${title} list`,
      flush: true,
      body: names.length === 0
        ? emptyState(emptyText)
        : el("div", { class: "rows" }, names.map((name) => listRow({
          title: name,
          sub: describe(entries[name]) || null,
          href: itemHash(page, name),
          inline: inlineRows,
        }))),
    }),
  );
  if (peek) openPeek(peek);
  if (extra) main.append(extra);
}

export function textField(key, value, { path = false, required = false, nullable = false, number = false } = {}) {
  const input = textInput(value ?? "", { required, type: number ? "number" : "text", min: number ? 0 : undefined });
  return { key, node: path ? pathField(key, input) : field(key, input), read: () => {
    const raw = input.value.trim();
    if (!raw && nullable) return null;
    return number ? Number(raw) : raw;
  } };
}
export function choiceField(key, value, choices) {
  const input = selectInput(value, choices);
  return { key, node: field(key, input), read: () => input.value };
}
export function boolField(key, value) {
  const input = checkbox(value);
  return { key, node: field(key, input), read: () => input.checked };
}
export function refsField(key, value, names) {
  const input = referenceInput(value, names);
  return { key, node: field(key, input.node), read: input.read };
}
export function jsonField(key, value) {
  const input = el("textarea", { class: "input input-mono", "aria-label": key }, JSON.stringify(value, null, 2));
  input.value = JSON.stringify(value, null, 2);
  return { key, node: field(key, input), read: () => JSON.parse(input.value) };
}
