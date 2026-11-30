// Endpoint: the form controls of a client (models, places, workspace directories). Each returns `{ node, read }`.

import { el } from "../../core/dom.js";
import { checkbox } from "../../components/form.js";
import { pathPicker } from "../../components/path-picker.js";
import { PLACE_LABELS, unenrolledPlaces } from "./model.js";

function enrollmentWarning(places) {
  return places.length ? el("span", { class: "hint" }, `No enrolled child for ${places.join(", ")}.`) : null;
}

function checkRow(box, label, extra = null) {
  return el("label", { class: "check-row" }, box, el("span", {}, label), extra);
}

/** "All models" plus one checkbox per configured alias / pool; the alias boxes are disabled while "All models" is on. */
export function modelsField(config, selected, onChange) {
  const chosen = selected || [];
  const configured = [...Object.keys(config.aliases || {}), ...Object.keys(config.pools || {})];
  const extra = chosen.filter((name) => name !== "*" && !configured.includes(name));
  const choices = [...new Set([...configured, ...extra])].sort();

  const all = checkbox(chosen.includes("*"), { value: "*", "aria-label": "All models" });
  const boxes = choices.map((alias) => ({
    alias, box: checkbox(chosen.includes(alias), { value: alias, "aria-label": `Model ${alias}` }),
  }));
  const sync = () => boxes.forEach(({ box }) => { box.disabled = all.checked; });
  all.addEventListener("change", () => {
    sync();
    onChange();
  });
  sync();

  const node = el("div", { class: "field wide", role: "group", "aria-label": "Models" },
    el("span", { class: "field-label" }, "Models"),
    checkRow(all, "All models", el("span", { class: "muted small" }, "every configured alias, including ones added later")),
    boxes.length === 0
      ? el("span", { class: "hint" }, "No aliases configured yet.")
      : el("div", { class: "check-box" }, boxes.map(({ alias, box }) =>
        el("label", { class: "check-row" }, box, el("span", { class: "item-name" }, alias)))));
  return {
    node,
    read: () => (all.checked ? ["*"] : boxes.filter(({ box }) => box.checked).map(({ alias }) => alias)),
  };
}

/** Host / Jail plus every enrolled child (and children the client already lists even if they are gone). */
export function placesField(client, enrolled) {
  const chosen = client.places || [];
  const children = new Set(enrolled || []);
  for (const place of chosen) if (place.startsWith("child:")) children.add(place);
  const choices = [...PLACE_LABELS, ...[...children].sort().map((place) => [place, place])];
  const boxes = choices.map(([value, label]) => ({
    value, label, box: checkbox(chosen.includes(value), { value, "aria-label": label }),
  }));
  const node = el("div", { class: "field", role: "group", "aria-label": "Places" },
    el("span", { class: "field-label" }, "Places"),
    el("div", { class: "check-box" }, boxes.map(({ box, label }) => checkRow(box, label))),
    enrollmentWarning(unenrolledPlaces(client, enrolled)),
    enrolled === null ? el("span", { class: "hint" }, "Could not load enrolled children.") : null);
  return { node, read: () => boxes.filter(({ box }) => box.checked).map(({ value }) => value) };
}

/** A growable list of directory paths with a picker per row. */
export function workspaceDirsField(initialRoots, onChange) {
  const rowsHost = el("div", { class: "stack" });
  const entries = [];

  const addRow = (value = "") => {
    const input = el("input", {
      class: "input input-mono", type: "text", placeholder: "/var/lib/client/workspaces", value,
      "aria-label": "Workspace directory",
    });
    const remove = el("button", { class: "btn btn-sm", type: "button" }, "Remove");
    const row = el("div", { class: "inline-form path-picker-row" }, pathPicker(input, { directories: true }), remove);
    const entry = { input, row };
    entries.push(entry);
    input.addEventListener("input", onChange);
    remove.addEventListener("click", () => {
      const index = entries.indexOf(entry);
      if (index >= 0) entries.splice(index, 1);
      row.remove();
      onChange();
    });
    rowsHost.append(row);
  };
  for (const root of initialRoots || []) addRow(root);

  const add = el("button", { class: "btn btn-sm", type: "button", onclick: () => {
    addRow("");
    entries[entries.length - 1]?.input.focus();
    onChange();
  } }, "Add directory");

  const node = el("div", { class: "field wide" },
    el("span", { class: "field-label" }, "Workspace directories"),
    rowsHost,
    el("div", { class: "row-actions" }, add),
    el("span", { class: "hint" }, "Absolute directory paths (empty = chat only)."));
  return { node, read: () => entries.map(({ input }) => input.value.trim()).filter(Boolean) };
}
