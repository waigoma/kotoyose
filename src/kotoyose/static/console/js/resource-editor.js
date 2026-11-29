import { el } from "./dom.js";
import { pathField } from "./path-picker.js";
import { NEW, field, textInput, validateName, libraryListCard, renderLibraryPage, itemHash, deleteControl } from "./library.js";
import { createDirtyTracker } from "./peek.js";

export function selectInput(value, choices) {
  const values = [...new Set([value, ...choices].filter((item) => item !== undefined && item !== null))];
  const input = el("select", { class: "input" }, values.map((item) => el("option", { value: item }, item)));
  input.value = value ?? values[0] ?? "";
  return input;
}

export function referenceInput(value, names) {
  const selected = new Set(value || []);
  const controls = [...new Set([...selected, ...names])].map((name) => {
    const input = el("input", { type: "checkbox", checked: selected.has(name) });
    return { name, input };
  });
  return {
    node: el("div", { class: "stack" }, controls.map(({ name, input }) => el("label", {}, input, " ", name))),
    read: () => controls.filter(({ input }) => input.checked).map(({ name }) => name),
  };
}

/** fields は保存キー・DOM・read() を返す。JSON の変換失敗はフォーム内に表示し、put は呼ばない。 */
export function resourcePage(main, { config, rest, refresh }, { key, page = key, title, fields, put, remove, defaults = {}, extra = null }) {
  const entries = config[key] || {};
  const selected = rest[0] || null;
  const isNew = selected === NEW;
  let peek = null;
  if (selected) {
    const value = isNew ? defaults : entries[selected];
    const back = `#/${page}`;
    if (!value) {
      peek = { title: selected, body: el("p", { class: "error" }, "Not found"), onClose: () => { location.hash = back; } };
    } else {
      const tracker = createDirtyTracker();
      const name = textInput(isNew ? "" : selected, { required: true, disabled: !isNew, "aria-label": "Name" });
      const status = el("p", { class: "error", role: "alert" });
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
      peek = { title: isNew ? `New ${title}` : selected, body: form, onClose: () => { location.hash = back; }, isDirty: tracker.isDirty };
    }
  }
  renderLibraryPage(main, { title, subtitle: "Native v2 definitions", newHash: itemHash(page, NEW), newLabel: `New ${title}`, listCard: libraryListCard({ title: `All ${title}`, ariaLabel: `${title} list`, names: Object.keys(entries).sort(), emptyText: "No definitions yet.", renderRow: (name) => el("a", { class: "row", href: itemHash(page, name) }, el("span", { class: "row-title" }, name), el("span", { class: "row-sub" }, entries[name].description || entries[name].path || entries[name].model || "")) }), peek });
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
  const input = el("input", { type: "checkbox", checked: Boolean(value) });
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
