// Library pages (Prompts, Skills). An entry is either managed (Kotoyose stores its content) or linked (it points at a
// file, or for skills a directory, that stays the source). The list shows which; the side peek edits the name,
// description and content, imports a linked entry into Kotoyose, and lists the aliases that use it.
// Skills add their file list through `filesSection`. pages/prompts and pages/skills supply the copy.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { codeEditor } from "../../components/code-editor.js";
import { confirmButton } from "../../components/confirm.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { field, textInput } from "../../components/form.js";
import { pathField } from "../../components/path-picker.js";
import { statusChip } from "../../components/badge.js";
import { loadTagsByName, tagChips } from "../../components/tags-field.js";
import { pathText } from "../../components/list.js";
import { createSettingsDisclosure } from "../../components/peek.js";
import { descriptionField } from "../../components/settings-parts.js";
import { errorLine, notice } from "../../components/states.js";
import { usageSection } from "../../components/used-by.js";
import { sourceTooltip } from "../sources/model.js";
import { loadSourcesData, skillInstalledFromSection } from "../sources/badges.js";
import { contentPane } from "./content-pane.js";

/** `#/<kind>/<name>` */
export function libraryHash(kind, name) {
  return entityHash(kind, name);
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
const BUSY_WITH_EDITS = "Save or revert your changes first.";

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

// Which skill file was open, so a re-render (after saving details, adding a file, …) shows the same one.
const openFiles = new Map();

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
 * The detail panel of a loaded entry.
 * @param {{ byName: Record<string, string[]>|null, error: string|null }} tags the kind's tags (loadTagsByName)
 * @returns {Promise<{ body: Node, isDirty: () => boolean }|null>} null when the page went away meanwhile
 */
async function detailPanel({ main, context, options, name, entry, sourceView = null, source = null, flash, present, tags }) {
  const { config, refresh } = context;
  const { kind, put, remove } = options;
  const configured = config[kind]?.[name] || {};
  const key = `${kind}/${name}`;
  const pane = contentPane({ kind, name, entry, mainPath: options.mainPath || null });
  const wanted = openFiles.get(key);
  if (wanted && wanted !== options.mainPath && (entry.files || []).some((file) => file.path === wanted)) {
    await pane.open(wanted);
  }
  if (!main.isConnected) return null;

  const description = descriptionField(entry.description);
  const describeChanged = () => description.value !== (entry.description ?? "");
  const tagList = tagChips(options.tagKind, name, tags.byName?.[name] ?? [], { error: tags.error, suggestions: Object.values(tags.byName || {}).flat() });
  // The saved name: a rename that succeeded moves it, so a retry after a failed tag save does not rename again.
  let current = name;
  let isDirty = () => false;

  // Re-read the entry (file list, sizes) and its tags, then redraw the panel, opening `selectPath`.
  const reload = async (selectPath = pane.path, message = null) => {
    openFiles.set(key, selectPath);
    const [next, freshTags] = await Promise.all([api.libraryEntry(kind, name), loadTagsByName(options.tagKind)]);
    if (!main.isConnected) return;
    const panel = await detailPanel({ main, context, options, name, entry: next, sourceView, source, flash: message, present, tags: freshTags });
    if (panel) present(panel);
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

  const editorForm = entityForm({
    name,
    renamable: true,
    className: "library-detail",
    header: { description, badge: modeChip(configured), tags: tagList },
    lead: detailNotices(entry, options),
    notice: flash,
    isChanged: () => describeChanged() || pane.isDirty() || current !== name,
    sections: [
      entry.mode === "linked" ? linkedBlock({ kind, name, entry, options, isDirty: () => isDirty(), refresh }) : null,
      sourceView || source ? skillInstalledFromSection(sourceView, source) : null,
      files,
      pane.node,
      usageSection(config, kind, name, options),
    ],
    back: `#/${kind}`,
    refresh,
    remove: async () => {
      await remove(current);
      openFiles.delete(key);
    },
    save: async (target) => {
      if (pane.isDirty()) await pane.save();
      const described = describeChanged();
      if (described) {
        const draft = description.value;
        const text = draft.trim() || null;
        await put(current, configured.path ? { path: configured.path, description: text } : { description: text });
        entry.description = draft;
      }
      if (target !== current) {
        const from = current;
        await api.renameLibraryEntry(kind, from, target);
        current = target;
        openFiles.delete(`${kind}/${from}`);
        openFiles.set(`${kind}/${target}`, pane.path);
      }
      await tagList.save(current);
      // A rename (this save or an earlier one whose tag save failed) moves the panel to the new name.
      if (current !== name) return { hash: libraryHash(kind, current) };
      openFiles.set(key, pane.path);
      if (described) return { refresh: SAVED };
      // The file list shows sizes, so redraw it after saving a file.
      if (files) {
        await reload(pane.path, SAVED);
        return {};
      }
      return { done: SAVED };
    },
  });
  isDirty = editorForm.isDirty;
  pane.onChange(() => editorForm.tracker.notify());
  return { body: editorForm.form, isDirty: editorForm.isDirty };
}

function newEntryPanel({ context, options, storage, tags }) {
  const { kind } = options;
  const tagList = tagChips(options.tagKind, null, [], { error: tags.error, suggestions: Object.values(tags.byName || {}).flat() });
  const description = descriptionField("");
  const content = codeEditor({ value: "", language: "markdown", ariaLabel: "Content", rows: 12 });
  if (options.contentPlaceholder) content.node.setAttribute("placeholder", options.contentPlaceholder);
  const path = textInput("", { placeholder: options.linkPlaceholder });
  const contentField = field("Content", content.node, { hint: el("span", { class: "hint" }, options.managedHint) });
  const link = createSettingsDisclosure({
    title: options.linkLabel,
    open: false,
    content: [
      pathField(options.linkedLabel, path, { directories: Boolean(options.linkDirectories), hint: el("p", { class: "hint" }, options.linkHint) }),
    ],
  });
  const linked = () => Boolean(path.value.trim());
  const badge = modeChip(null);
  const { form, isDirty } = entityForm({
    name: null,
    namePlaceholder: options.namePlaceholder,
    header: { description, badge, tags: tagList },
    lead: [storage === "memory" ? notice(MEMORY_PAGE_WARNING) : null],
    sections: [contentField, link.details],
    back: `#/${kind}`,
    refresh: context.refresh,
    save: async (target) => {
      const text = description.value.trim() || null;
      await options.put(target, linked()
        ? { path: path.value.trim(), description: text }
        : { description: text, content: content.read() });
      await tagList.save(target);
      return { hash: libraryHash(kind, target) };
    },
  });
  const syncMode = () => {
    const isLinked = linked();
    contentField.hidden = isLinked;
    badge.textContent = isLinked ? "Linked" : "Managed";
  };
  form.addEventListener("input", syncMode);
  form.addEventListener("change", syncMode);
  return { body: form, isDirty };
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
 * @param {string} options.tagKind the tag kind of these entries: "prompt" or "skill"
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
  const { config } = context;
  const { kind } = options;
  const entries = config[kind] || {};
  const [status, tags, sourcesData] = await Promise.all([
    loadLibraryStatus(kind),
    loadTagsByName(options.tagKind),
    kind === "skills" ? loadSourcesData() : Promise.resolve(null),
  ]);
  if (!main.isConnected) return;
  const storage = status?.storage || null;
  await entityPage(main, context, {
    route: kind,
    title: options.title,
    subtitle: options.subtitle,
    newLabel: options.newLabel,
    singular: options.singular,
    items: entries,
    listTitle: `All ${kind}`,
    emptyText: options.emptyText,
    emptyAction: true,
    notices: [storage === "memory" ? notice(MEMORY_PAGE_WARNING) : null],
    tagKind: options.tagKind,
    tagsByName: tags.byName,
    row: (name, entry) => {
      const marks = libraryRowMeta(entry, status?.items?.[name]);
      const mode = marks.pop().textContent;
      const summary = [entry.description || entry.path, ...marks.map((mark) => mark?.textContent),
        sourceTooltip(sourcesData?.lookup(kind, name))]
        .filter(Boolean).join(" · ");
      return { sub: summary || null, aside: mode };
    },
    showLoading: true,
    editor: async ({ name, isNew, present }) => {
      if (isNew) return newEntryPanel({ context, options, storage, tags });
      const entry = await api.libraryEntry(kind, name);
      if (!main.isConnected) return null;
      const sourceView = sourcesData?.lookup(kind, name) || null;
      return detailPanel({
        main,
        context,
        options,
        name,
        entry,
        sourceView,
        source: sourceView ? sourcesData.sourceFor(sourceView) : null,
        flash: context.notice,
        present,
        tags,
      });
    },
  });
}
