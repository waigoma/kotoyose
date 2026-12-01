// Aliases: named model + connection + execution settings. List with connection / place chips, editor in a side peek.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { deleteControl } from "../../components/confirm.js";
import { NEW, field, textInput, validateName } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { createDirtyTracker, openPeek } from "../../components/peek.js";
import { emptyState, errorLine } from "../../components/states.js";
import { aliasControls } from "./form.js";

export const aliasHash = (name) => `#/aliases/${encodeSegment(name)}`;
const BACK = "#/aliases";
const DEFAULTS = { place: "local", surface: "read", approval: "auto", skills_mode: "index" };

function aliasRow(name, alias, selected) {
  return listRow({
    title: name,
    sub: [alias.model, alias.description].filter(Boolean).join(" · ") || null,
    chips: [alias.connection, alias.place || "local"].filter(Boolean),
    href: aliasHash(name),
    selected,
  });
}

function editor({ name: selectedName, isNew, value, config, children, refresh }) {
  const tracker = createDirtyTracker();
  const name = textInput(isNew ? "" : selectedName, { required: true, disabled: !isNew, "aria-label": "Name" });
  const status = errorLine();
  const { sections, controls } = aliasControls(value, config, children);
  const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create" : "Save changes");
  const deletion = isNew ? null : deleteControl({
    label: "Delete", onDelete: () => api.deleteAlias(selectedName), status, backHash: BACK,
    onDeleted: () => tracker.markClean(), setBusy: (busy) => { save.disabled = busy; },
  });
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const target = validateName(name.value, isNew);
    if (target.error) { status.textContent = target.error; return; }
    save.disabled = true;
    status.textContent = "";
    try {
      await api.putAlias(target.name, Object.fromEntries(controls.map((control) => [control.key, control.read()])));
      tracker.markClean();
      if (isNew) location.hash = aliasHash(target.name);
      else await refresh();
    } catch (error) { status.textContent = error.message; }
    finally { save.disabled = false; }
  } }, field("Name", name), sections, status, el("div", { class: "form-actions" }, deletion, save));
  tracker.attach(form);
  return { body: form, isDirty: tracker.isDirty };
}

export async function renderAliases(main, { config, rest = [], refresh }) {
  let children = [];
  try { children = (await api.children()).children || []; } catch { /* Local aliases remain editable. */ }
  if (!main.isConnected) return;
  const aliases = config.aliases || {};
  const selected = rest[0] || null;
  const names = Object.keys(aliases).sort();
  main.append(
    pageHeader({
      title: "Aliases",
      subtitle: "Named agents that clients call by name: a model, the connection that serves it, where it runs and what it may use.",
      actions: el("a", { class: "btn btn-primary", href: aliasHash(NEW) }, "New alias"),
    }),
    card({
      title: "All aliases",
      count: names.length,
      ariaLabel: "Aliases list",
      flush: true,
      body: names.length
        ? el("div", { class: "rows" }, names.map((name) => aliasRow(name, aliases[name], name === selected)))
        : emptyState("No aliases yet. Create one to give a model a name clients can call."),
    }),
  );
  if (!selected) return;
  const isNew = selected === NEW;
  const value = isNew ? DEFAULTS : aliases[selected];
  if (!value) {
    openPeek({ title: selected, body: errorLine("Not found"), onClose: () => { location.hash = BACK; } });
    return;
  }
  const { body, isDirty } = editor({ name: selected, isNew, value, config, children, refresh });
  openPeek({ title: isNew ? "New alias" : selected, body, onClose: () => { location.hash = BACK; }, isDirty });
}
