// Library pages (Prompts, Skills). An entry is either managed (Kotoyose stores its content) or linked (it points at a
// file, or for skills a directory, that stays the source). The list shows which; the side peek edits the name,
// description and content, imports a linked entry into Kotoyose, and lists the aliases that use it.
// Skills add their file list through `filesSection`.

import { api, encodeSegment } from "../core/api.js";
import { append, el } from "../core/dom.js";
import { usageByRef } from "../core/references.js";
import { card } from "./card.js";
import { codeEditor } from "./code-editor.js";
import { confirmButton, deleteControl } from "./confirm.js";
import { NEW, field, formSection, pathField, textInput, validateName } from "./form.js";
import { statusChip } from "./badge.js";
import { attachmentTags, listRow, pathText } from "./list.js";
import { pageHeader } from "./page.js";
import { createSettingsDisclosure, openPeek } from "./peek.js";
import { emptyState, errorLine, errorState, loadingState, notice } from "./states.js";

/** `#/<kind>/<name>` */
export function libraryHash(kind, name) {
  return `#/${kind}/${encodeSegment(name)}`;
}

/** "Managed" or "Linked" for a configuration entry (`path` set means linked). */
export function modeLabel(entry) {
  return entry && entry.path ? "Linked" : "Managed";
}

function modeChip(entry) {
  return el("span", { class: "chip" }, modeLabel(entry));
}

const MEMORY_WARNING = "Content is kept in memory only — configure PostgreSQL to persist it.";
const MEMORY_PAGE_WARNING = "Managed content is kept in memory only and is lost when the server restarts — configure PostgreSQL to persist it.";

/**
 * `GET /admin/library/{kind}`: storage and per-entry state without the content, or null when the server does not
 * offer it (an older backend answers 404) or it failed; the page then shows what the configuration alone says.
 * @returns {Promise<{ storage: "postgres"|"memory", items: Record<string, { mode: "managed"|"linked",
 *   exists: boolean|null, file_count: number|null, missing_content: boolean }> }|null>}
 */
export async function loadLibraryStatus(kind) {
  try {
    const status = await api.libraryList(kind);
    return status && typeof status === "object" ? { storage: status.storage || null, items: status.items || {} } : null;
  } catch {
    return null;
  }
}

/** Right-hand marks of a list row: file count (skills), problems, then Managed / Linked. */
export function libraryRowMeta(entry, item) {
  const mode = item?.mode ? (item.mode === "linked" ? "Linked" : "Managed") : modeLabel(entry);
  const files = typeof item?.file_count === "number"
    ? el("span", { class: "mono small muted" }, `${item.file_count} ${item.file_count === 1 ? "file" : "files"}`)
    : null;
  return [
    files,
    item?.mode === "linked" && item.exists === false ? statusChip({ tone: "negative", label: "Missing file" }) : null,
    item?.missing_content ? statusChip({ tone: "warning", label: "No content" }) : null,
    el("span", { class: "chip" }, mode),
  ];
}

/** "Used by": the aliases that list `name` under `kind` (prompts, skills, mcps), linked to their editors. */
export function usageSection(config, kind, name, { singular, usageHint = null }) {
  const aliases = usageByRef(config, kind).get(name)?.models || [];
  return formSection({
    title: "Used by",
    actions: el("span", { class: "mono small muted" }, String(aliases.length)),
    fields: [
      aliases.length
        ? attachmentTags(aliases, (alias) => `#/aliases/${encodeSegment(alias)}`)
        : el("p", { class: "hint" }, `No alias uses this ${singular} yet.`),
      usageHint ? el("p", { class: "hint" }, usageHint) : null,
    ],
  });
}
const BUSY_WITH_EDITS = "Save or revert your changes first.";
const SAVED = "Saved.";

// Which skill file was open, so a re-render (after saving details, adding a file, …) shows the same one.
const openFiles = new Map();

/**
 * The editor for an entry's content. Prompts have one document; skills open `SKILL.md` or another file by path.
 * @returns {{ node: HTMLElement, path: string|null, isDirty: () => boolean, open: (path: string) => Promise<void>,
 *   save: () => Promise<void>, revert: () => void, onChange: (callback: () => void) => void }}
 */
function contentPane({ kind, name, entry, mainPath, readOnlyReason }) {
  const editor = codeEditor({ value: entry.content ?? "", language: "markdown", ariaLabel: "Content", rows: 14 });
  const fileLabel = el("span", { class: "mono small muted" }, mainPath || "");
  const revert = el("button", { class: "btn btn-sm", type: "button", disabled: true }, "Revert");
  const blocked = readOnlyReason ? notice(readOnlyReason, { tone: "negative" }) : null;
  editor.node.hidden = Boolean(readOnlyReason);
  let path = mainPath;
  let saved = entry.content ?? "";
  const listeners = [];
  const changed = () => {
    revert.disabled = editor.read() === saved;
    for (const callback of listeners) callback();
  };
  editor.node.addEventListener("input", changed);
  revert.addEventListener("click", () => {
    editor.setValue(saved);
    changed();
  });
  const isMain = () => !mainPath || path === mainPath;
  return {
    node: el("section", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("div", { class: "section-heading" }, el("h3", { class: "sub-title" }, "Content"), fileLabel),
        readOnlyReason ? null : revert),
      blocked,
      editor.node),
    get path() { return path; },
    isDirty: () => !readOnlyReason && editor.read() !== saved,
    onChange: (callback) => listeners.push(callback),
    async open(next) {
      if (next === mainPath) {
        saved = entry.content ?? "";
      } else {
        const file = await api.skillFile(name, next);
        saved = file.content ?? "";
      }
      path = next;
      fileLabel.textContent = next;
      editor.setValue(saved);
      changed();
    },
    async save() {
      const text = editor.read();
      if (isMain()) await api.putLibraryContent(kind, name, text);
      else await api.putSkillFile(name, path, text);
      saved = text;
      if (isMain()) entry.content = text;
      changed();
    },
    revert: () => {
      editor.setValue(saved);
      changed();
    },
  };
}

function linkedBlock({ kind, name, entry, options, isDirty, refresh }) {
  const status = errorLine();
  const missing = entry.target === "missing";
  const importButton = confirmButton({
    label: "Import into Kotoyose",
    confirmLabel: "Confirm import",
    className: "btn btn-sm",
    status,
    onConfirm: async () => {
      if (isDirty()) throw new Error(BUSY_WITH_EDITS);
      const result = await api.importLibraryEntry(kind, name);
      const files = Number(result?.files) || 0;
      await refresh({ notice: kind === "skills"
        ? `Imported ${files} ${files === 1 ? "file" : "files"} into Kotoyose.`
        : "Imported into Kotoyose." });
    },
  });
  importButton.disabled = missing;
  return el("div", { class: "field linked-source" },
    el("span", { class: "field-label" }, options.linkedLabel),
    el("div", { class: "linked-path" }, pathText(entry.path)),
    el("p", { class: "hint" }, options.linkedHint),
    el("div", { class: "inline-actions" }, importButton,
      el("span", { class: "hint" }, missing ? "Nothing to import: the path does not exist." : options.importHint)),
    status);
}

function detailNotices(entry, options) {
  const notes = [];
  if (entry.mode === "managed" && entry.storage === "memory") notes.push(notice(MEMORY_WARNING));
  if (entry.mode === "linked" && entry.target === "missing") {
    notes.push(notice(`The linked ${options.linkedNoun} does not exist: ${entry.path}`));
  }
  if (entry.mode === "managed" && entry.exists === false) {
    notes.push(notice(`No content is stored for this ${options.singular} yet.`, { tone: "info" }));
  }
  return notes;
}

/**
 * Build the detail form for a loaded entry and show it in the peek.
 * @returns {Promise<void>}
 */
async function showDetail({ main, context, options, name, entry, back }) {
  const { config, refresh, notice: flash } = context;
  const { kind, put, remove } = options;
  const configured = config[kind]?.[name] || {};
  const key = `${kind}/${name}`;
  const unreadable = entry.content === null && entry.error ? `Cannot edit the content here: ${entry.error}` : null;
  const pane = contentPane({ kind, name, entry, mainPath: options.mainPath || null, readOnlyReason: unreadable });
  const wanted = openFiles.get(key);
  if (wanted && wanted !== options.mainPath && (entry.files || []).some((file) => file.path === wanted)) {
    try { await pane.open(wanted); } catch { openFiles.delete(key); }
  }
  if (!main.isConnected) return;

  const nameInput = textInput(name, { required: true, "aria-label": "Name" });
  const description = textInput(entry.description ?? "", { "aria-label": "Description" }, { mono: false });
  const status = errorLine();
  // "Saved." sits next to the button; anything else (an import result) leads the panel.
  const done = el("p", { class: "hint form-status", role: "status" }, flash === SAVED ? flash : null);
  const lead = flash && flash !== SAVED ? notice(flash, { tone: "info" }) : null;
  const save = el("button", { class: "btn btn-primary", type: "submit", disabled: true }, "Save changes");
  let deleted = false;
  const detailsChanged = () => nameInput.value.trim() !== name || description.value !== (entry.description ?? "");
  const isDirty = () => !deleted && (detailsChanged() || pane.isDirty());
  const sync = () => {
    save.disabled = !isDirty();
    if (isDirty()) done.textContent = "";
  };
  pane.onChange(sync);

  // Re-read the entry (file list, sizes) and redraw the panel, opening `selectPath`.
  const reload = async (selectPath = pane.path, message = null) => {
    openFiles.set(key, selectPath);
    const next = await api.libraryEntry(kind, name);
    if (!main.isConnected) return;
    await showDetail({ main, context: { ...context, notice: message }, options, name, entry: next, back });
  };
  const files = options.filesSection?.({
    entry, name, pane, reload,
    guard: () => (pane.isDirty() ? BUSY_WITH_EDITS : null),
    select: async (path) => {
      if (pane.isDirty()) throw new Error(BUSY_WITH_EDITS);
      await pane.open(path);
      openFiles.set(key, path);
    },
  }) || null;

  const deletion = deleteControl({
    label: "Delete",
    onDelete: () => remove(name),
    status,
    backHash: back,
    onDeleted: () => { deleted = true; openFiles.delete(key); },
    setBusy: (busy) => { save.disabled = busy; },
  });

  const form = el("form", { class: "form library-detail", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const target = validateName(nameInput.value, false);
    if (target.error) { status.textContent = target.error; return; }
    save.disabled = true;
    status.textContent = "";
    done.textContent = "";
    try {
      if (pane.isDirty()) await pane.save();
      const describeChanged = description.value !== (entry.description ?? "");
      if (describeChanged) {
        const text = description.value.trim();
        const body = configured.path ? { path: configured.path, description: text || null } : { description: text || null };
        await put(name, body);
        entry.description = description.value;
      }
      if (target.name !== name) {
        await api.renameLibraryEntry(kind, name, target.name);
        openFiles.delete(key);
        openFiles.set(`${kind}/${target.name}`, pane.path);
        location.hash = libraryHash(kind, target.name);
        return;
      }
      if (describeChanged) {
        openFiles.set(key, pane.path);
        await refresh({ notice: SAVED });
        return;
      }
      // The file list shows sizes, so redraw it after saving a file.
      if (files) {
        await reload(pane.path, SAVED);
        return;
      }
      done.textContent = SAVED;
    } catch (error) {
      status.textContent = error.message;
    }
    sync();
  } },
  lead,
  detailNotices(entry, options),
  el("div", { class: "form-grid" },
    field("Name", nameInput),
    field("Description", description, { wide: true })),
  entry.mode === "linked" ? linkedBlock({ kind, name, entry, options, isDirty, refresh }) : null,
  files,
  pane.node,
  usageSection(config, kind, name, options),
  status,
  el("div", { class: "form-actions" }, deletion, el("div", { class: "form-actions-end" }, done, save)));
  form.addEventListener("input", sync);

  openPeek({
    title: name,
    titleMono: true,
    badge: modeChip(configured),
    body: form,
    onClose: () => { location.hash = back; },
    isDirty,
  });
}

function newEntryForm({ options, storage }) {
  const { kind } = options;
  const name = textInput("", { required: true, "aria-label": "Name", placeholder: options.namePlaceholder });
  const description = textInput("", { "aria-label": "Description" }, { mono: false });
  const content = codeEditor({ value: "", language: "markdown", ariaLabel: "Content", rows: 12 });
  if (options.contentPlaceholder) content.node.setAttribute("placeholder", options.contentPlaceholder);
  const path = textInput("", { placeholder: options.linkPlaceholder });
  const contentField = field("Content", content.node,
    { hint: el("span", { class: "hint" }, options.managedHint) });
  const link = createSettingsDisclosure({
    title: options.linkLabel,
    open: false,
    content: [
      pathField(options.linkedLabel, path, { directories: Boolean(options.linkDirectories), hint: el("p", { class: "hint" }, options.linkHint) }),
    ],
  });
  const status = errorLine();
  const create = el("button", { class: "btn btn-primary", type: "submit" }, "Create");
  let dirty = false;
  const linked = () => Boolean(path.value.trim());
  const sync = () => {
    dirty = true;
    contentField.hidden = linked();
  };
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (create.disabled) return;
    const target = validateName(name.value, true);
    if (target.error) { status.textContent = target.error; return; }
    create.disabled = true;
    status.textContent = "";
    const text = description.value.trim() || null;
    try {
      await options.put(target.name, linked()
        ? { path: path.value.trim(), description: text }
        : { description: text, content: content.read() });
      dirty = false;
      location.hash = libraryHash(kind, target.name);
    } catch (error) {
      status.textContent = error.message;
    } finally {
      create.disabled = false;
    }
  } },
  storage === "memory" ? notice(MEMORY_PAGE_WARNING) : null,
  el("div", { class: "form-grid" },
    field("Name", name),
    field("Description", description, { wide: true })),
  contentField,
  link.details,
  status,
  el("div", { class: "form-actions" }, el("div", { class: "form-actions-end" }, create)));
  form.addEventListener("input", sync);
  return { form, isDirty: () => dirty };
}

/**
 * Render a library page: header, list, and the peek for `#/<kind>/<name>` or `#/<kind>/new`.
 * @param {HTMLElement} main
 * @param {{ config: object, rest: string[], refresh: Function, notice?: string|null }} context
 * @param {object} options
 * @param {"prompts"|"skills"} options.kind config collection, route segment, and library API kind
 * @param {string} options.title
 * @param {string} options.subtitle
 * @param {string} options.newLabel
 * @param {string} options.singular "prompt" / "skill"
 * @param {string} options.emptyText
 * @param {(name: string, body: object) => Promise<unknown>} options.put the configuration CRUD write
 * @param {(name: string) => Promise<unknown>} options.remove
 * @param {string|null} [options.mainPath] file name of the main document (skills: "SKILL.md")
 * @param {string} options.linkLabel new-form disclosure title, e.g. "Link an existing file instead"
 * @param {string} options.linkedLabel label of the path, e.g. "Linked file"
 * @param {string} options.linkedNoun what the path names in warnings ("file", "path")
 * @param {string} options.linkedHint / options.importHint / options.managedHint / options.linkHint copy
 * @param {boolean} [options.linkDirectories] the path picker chooses directories
 * @param {string|null} [options.usageHint] extra line under "Used by"
 * @param {(ctx: object) => Node|null} [options.filesSection] extra section above the content (skills)
 */
export async function libraryPage(main, context, options) {
  const { config, rest } = context;
  const { kind } = options;
  const entries = config[kind] || {};
  const selected = rest[0] || null;
  const back = `#/${kind}`;
  const names = Object.keys(entries).sort();
  const status = await loadLibraryStatus(kind);
  if (!main.isConnected) return;
  const storage = status?.storage || null;
  append(main, [
    pageHeader({
      title: options.title,
      subtitle: options.subtitle,
      actions: el("a", { class: "btn btn-primary", href: libraryHash(kind, NEW) }, options.newLabel),
    }),
    storage === "memory" ? notice(MEMORY_PAGE_WARNING) : null,
    card({
      title: `All ${kind}`,
      count: names.length,
      ariaLabel: `${options.title} list`,
      flush: true,
      body: names.length === 0
        ? emptyState(options.emptyText, el("a", { class: "btn btn-sm", href: libraryHash(kind, NEW) }, options.newLabel))
        : el("div", { class: "rows" }, names.map((name) => {
          const entry = entries[name] || {};
          return listRow({
            title: name,
            sub: entry.description || (entry.path ? pathText(entry.path) : null),
            meta: libraryRowMeta(entry, status?.items?.[name]),
            href: libraryHash(kind, name),
            selected: name === selected,
          });
        })),
    }),
  ]);
  if (!selected) return;
  const onClose = () => { location.hash = back; };
  if (selected === NEW) {
    const { form, isDirty } = newEntryForm({ options, storage });
    openPeek({ title: options.newLabel, body: form, onClose, isDirty });
    return;
  }
  if (!entries[selected]) {
    openPeek({ title: selected, titleMono: true, body: errorState(`No ${options.singular} named "${selected}".`), onClose });
    return;
  }
  const load = async () => {
    openPeek({ title: selected, titleMono: true, badge: modeChip(entries[selected]), body: loadingState(), onClose });
    let entry;
    try {
      entry = await api.libraryEntry(kind, selected);
    } catch (error) {
      if (!main.isConnected) return;
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => { load(); } }, "Retry");
      openPeek({ title: selected, titleMono: true, badge: modeChip(entries[selected]), body: errorState(error.message, retry), onClose });
      return;
    }
    if (!main.isConnected) return;
    await showDetail({ main, context, options, name: selected, entry, back });
  };
  await load();
}
