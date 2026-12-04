// List + side-peek shell for the configuration collections (Prompts, Skills, MCPs, Aliases, Combos).
// `entityPage` draws the header, the list card and the peek for `#/<route>/<name>` or `#/<route>/new`;
// `entityForm` is the editor inside that peek: Name, the page's sections, the error line, and the actions row with
// delete (two-step) and save. Both are API-free: pages pass what loading, saving and deleting do.

import { encodeSegment } from "../core/api.js";
import { append, el } from "../core/dom.js";
import { distinctTags, filterByTags, groupByTag, sortNames, TAG_SORT_KEY } from "../core/tag-view.js";
import { card } from "./card.js";
import { deleteControl } from "./confirm.js";
import { NEW, field, textInput, validateName } from "./form.js";
import { listRow } from "./list.js";
import { pageHeader } from "./page.js";
import { createDirtyTracker, openPeek } from "./peek.js";
import { emptyState, errorLine, errorState, loadingState, notice } from "./states.js";
import { tagControls } from "./tag-controls.js";

// The tag view (filter, grouping, sort) of each collection page, kept while the page is redrawn.
const tagViews = new Map();

export function resetTagViews() {
  tagViews.clear();
}

/** The notice a save passes to `refresh`; entityForm shows it next to the save button. */
export const SAVED = "Saved.";

/** A list section's heading with the number of rows under it. */
function groupHeading(label, count) {
  return el("h3", { class: "sub-title group-title" }, label, el("span", { class: "group-count mono" }, String(count)));
}

/** `#/<route>/<name>` */
export function entityHash(route, name) {
  return `#/${route}/${encodeSegment(name)}`;
}

/**
 * Render a collection page and, for `#/<route>/<name>` or `#/<route>/new`, its side peek.
 * @param {HTMLElement} main
 * @param {{ rest: string[] }} context
 * @param {object} options
 * @param {string} options.route hash segment, e.g. "mcps"
 * @param {string} options.title page title
 * @param {string} options.subtitle one line on what the page is for
 * @param {string} options.newLabel create action and the new-entry panel title
 * @param {string} options.singular what one entry is called ("prompt"), for "No prompt named …"
 * @param {Record<string, object>} options.items the configuration collection
 * @param {boolean} [options.ordered] keep the order of `items` (the server's) instead of sorting by name
 * @param {string} options.listTitle list card heading
 * @param {string} [options.listLabel] accessible name of the list card
 * @param {(value: object) => string} [options.groupBy] section label for each list entry
 * @param {string} options.emptyText
 * @param {boolean} [options.emptyAction] offer the create link in the empty state
 * @param {(name: string, value: object) => object} [options.row] listRow options besides title, href and selected
 * @param {Array<Node|null>} [options.notices] between the header and the list
 * @param {string|null} [options.tagKind] the entries carry tags of this kind: tag controls go above the list
 * @param {Record<string, string[]>|null} [options.tagsByName] those tags by entry name (null when they did not load)
 * @param {Node|null} [options.extra] after the list
 * @param {Array<Node|null>} [options.headerActions] page header actions placed before the create link
 * @param {string} [options.newClass] classes of the header's create link (a primary button by default)
 * @param {Array<Node|null>} [options.listActions] actions in the list card's head
 * @param {Node|null} [options.listHead] column headings over the rows; a grouped list with one then drops the card's
 *   own title and count (each group heading carries its count)
 * @param {object} [options.defaults] the value a new entry starts from
 * @param {(name: string, value: object) => object|Node|null} [options.badge] header badge of an existing entry's panel
 * @param {boolean} [options.showLoading] for an existing entry, show a loading panel while `editor` resolves; a
 *   failure offers Retry
 * @param {(args: { name: string, isNew: boolean, value: object, present: (panel: object) => void }) =>
 *   Promise<{ body: Node|Node[], isDirty?: () => boolean, badge?: object|Node|null }>} options.editor
 *   builds the panel body (usually an entityForm); it runs after the list is drawn. `present(panel)` shows a rebuilt
 *   panel later (after reloading the entry) with the same title.
 */
export async function entityPage(main, context, options) {
  const {
    route, title, subtitle, newLabel, singular, items = {}, listTitle, listLabel = `${title} list`, emptyText,
    emptyAction = false, ordered = false, row = () => ({}), notices = [], tagKind = null, tagsByName = null, extra = null, headerActions = [],
    listActions = [], listHead = null, groupBy = null, defaults = {}, badge = () => null, showLoading = false, editor, newClass = "btn btn-primary",
  } = options;
  const selected = context.rest?.[0] || null;
  const names = ordered ? Object.keys(items) : Object.keys(items).sort();
  const newLink = (className) => el("a", { class: className, href: entityHash(route, NEW) }, newLabel);
  // The view the tag controls report. The router redraws the page on every hash change (opening or closing an
  // entry), so the view is kept per route and the controls restart from it.
  let view = tagViews.get(route) ?? { tags: [], group: false, sort: TAG_SORT_KEY.NAME };
  const rowFor = (name) => listRow({
    title: name,
    ...row(name, items[name] || {}),
    href: entityHash(route, name),
    selected: name === selected,
  });
  // The configured entries as the view arranges them: filtered by every chosen tag, sorted, optionally by tag.
  const listBody = () => {
    if (names.length === 0) return emptyState(emptyText, emptyAction ? newLink("btn btn-sm") : null);
    const filtered = filterByTags(names, tagsByName, view.tags);
    const visible = ordered ? filtered : sortNames(filtered, view.sort, tagsByName);
    if (visible.length === 0) return emptyState("No entries have all the selected tags.");
    if (groupBy) {
      const groups = new Map();
      for (const name of visible) {
        const group = groupBy(items[name]);
        if (!groups.has(group)) groups.set(group, []);
        groups.get(group).push(rowFor(name));
      }
      return [...groups].map(([group, rows]) => el("section", { class: "tag-group", "aria-label": group },
        groupHeading(group, rows.length), el("div", { class: "rows" }, rows)));
    }
    if (!view.group) return el("div", { class: "rows" }, visible.map(rowFor));
    return groupByTag(visible, tagsByName).map((group) => el("section", { class: "tag-group", "aria-label": group.tag },
      groupHeading(group.tag, group.names.length),
      el("div", { class: "rows" }, group.names.map(rowFor))));
  };
  const shownCount = () => {
    const shown = view.tags.length ? filterByTags(names, tagsByName, view.tags).length : names.length;
    return shown === names.length ? names.length : `${shown} of ${names.length}`;
  };
  const listSlot = el("div", { class: "entity-list" });
  const bare = Boolean(listHead && groupBy);
  const drawList = () => listSlot.replaceChildren(card({
    title: bare ? null : listTitle,
    count: bare ? null : shownCount(),
    actions: listActions,
    ariaLabel: listLabel,
    flush: true,
    body: [names.length ? listHead : null, listBody()],
  }));
  const tagBar = tagKind && distinctTags(tagsByName).length
    ? tagControls({ tagsByName, view, onChange: (next) => { view = next; tagViews.set(route, next); drawList(); } })
    : null;
  if (tagBar) view = tagBar.view;
  else if (tagViews.has(route)) {
    // No tag bar to undo a saved filter (the last tag was removed, or tags failed to load): start from the default view.
    tagViews.delete(route);
    view = { tags: [], group: false, sort: TAG_SORT_KEY.NAME };
  }
  drawList();
  append(main, [
    pageHeader({ title, subtitle, actions: [...headerActions, newLink(newClass)] }),
    notices,
    tagBar?.node ?? null,
    listSlot,
    extra,
  ]);
  if (!selected) return;

  const back = `#/${route}`;
  const onClose = () => { location.hash = back; };
  const isNew = selected === NEW;
  const value = isNew ? defaults : items[selected];
  const head = isNew
    ? { title: newLabel, titleMono: false, badge: null }
    : { title: selected, titleMono: true, badge: value ? badge(selected, value) : null };
  if (!value) {
    openPeek({ ...head, body: errorState(`No ${singular} named "${selected}".`), onClose });
    return;
  }
  const present = (panel) => {
    openPeek({ ...head, ...(panel.badge !== undefined ? { badge: panel.badge } : {}), body: panel.body, onClose,
      isDirty: panel.isDirty || null });
  };
  const show = async () => {
    if (showLoading && !isNew) openPeek({ ...head, body: loadingState(), onClose });
    let panel;
    try {
      panel = await editor({ name: selected, isNew, value, present });
    } catch (error) {
      if (!main.isConnected) return;
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => { show(); } }, "Retry");
      openPeek({ ...head, body: errorState(error.message, retry), onClose });
      return;
    }
    if (!main.isConnected || !panel) return;
    present(panel);
  };
  await show();
}

/**
 * The editor form of one entry. One createDirtyTracker decides whether there are unsaved edits; a save that
 * navigates or a delete releases it first, so leaving does not ask to discard.
 * @param {object} options
 * @param {string|null} options.name the saved name; null for a new entry
 * @param {string} [options.nameLabel] label for the entity identifier
 * @param {typeof validateName} [options.validate] validator for the entity identifier
 * @param {boolean} [options.renamable] an existing entry's Name can be edited (rename on save)
 * @param {string} [options.namePlaceholder]
 * @param {string|null} [options.nameHint]
 * @param {Array<Node|null>} [options.beside] fields in the grid next to Name
 * @param {Array<Node|Node[]|null>} options.sections the rest of the form, in order
 * @param {Array<Node|null>} [options.lead] notices above everything
 * @param {string|null} [options.notice] the page's `context.notice`: "Saved." shows next to the button, any other
 *   text as a note at the top
 * @param {boolean} [options.requireChanges] keep the save button disabled until something changed (existing entries)
 * @param {(() => boolean)|null} [options.isChanged] value-based dirty check (createDirtyTracker `isChanged`); a changed
 *   Name always counts
 * @param {(name: string) => Promise<{ hash?: string, refresh?: string|null, done?: string }|void>} options.save
 *   called with the validated name (new, renamed or unchanged); its result says what happens next: `hash` navigates,
 *   `refresh` re-renders the page with that notice, `done` shows a status next to the button. A thrown error is shown
 *   in the form.
 * @param {(() => Promise<unknown>)|null} [options.remove] deletes the entry; the panel then goes back to `back`
 * @param {string} options.back the list hash
 * @param {(options?: { notice?: string|null }) => Promise<unknown>} [options.refresh] the page's context.refresh
 * @param {string} [options.className] extra form classes
 * @returns {{ form: HTMLFormElement, tracker: ReturnType<typeof createDirtyTracker>, isDirty: () => boolean,
 *   status: HTMLElement, nameInput: HTMLInputElement, sync: () => void }}
 */
export function entityForm({
  name, nameLabel = "Name", validate = validateName, renamable = false, namePlaceholder = null, nameHint = null, beside = [], sections, lead = [], notice: flash = null,
  requireChanges = false, isChanged = null, save, remove = null, removeLabel = "Delete", back, refresh = async () => {}, className = "",
}) {
  const isNew = name === null;
  const nameInput = textInput(isNew ? "" : name, {
    required: true, disabled: !isNew && !renamable, "aria-label": nameLabel, placeholder: namePlaceholder,
  });
  const nameField = field(nameLabel, nameInput, { hint: nameHint ? el("span", { class: "hint" }, nameHint) : null });
  const nameChanged = () => !isNew && nameInput.value.trim() !== name;
  const tracker = createDirtyTracker(null, { isChanged: isChanged ? () => nameChanged() || isChanged() : null });
  const status = errorLine();
  const done = el("p", { class: "hint form-status", role: "status" }, flash === SAVED ? flash : null);
  const button = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create" : "Save changes");
  let busy = false;
  const sync = () => {
    button.disabled = busy || (requireChanges && !isNew && !tracker.isDirty());
    if (tracker.isDirty()) done.textContent = "";
  };
  tracker.onChange(sync);
  const deletion = isNew || !remove ? null : deleteControl({
    label: removeLabel,
    onDelete: remove,
    status,
    backHash: back,
    onDeleted: () => tracker.release(),
    setBusy: (value) => { busy = value; sync(); },
  });
  const form = el("form", { class: className ? `form ${className}` : "form", onsubmit: async (event) => {
    event.preventDefault();
    if (button.disabled) return;
    const target = validate(nameInput.value, isNew || nameChanged());
    if (target.error) {
      status.textContent = target.error;
      return;
    }
    busy = true;
    sync();
    status.textContent = "";
    done.textContent = "";
    let outcome;
    try {
      outcome = await save(target.name) || {};
    } catch (error) {
      status.textContent = error.message;
      busy = false;
      sync();
      return;
    }
    busy = false;
    if (outcome.hash) {
      tracker.release();
      location.hash = outcome.hash;
      return;
    }
    tracker.markClean();
    if ("refresh" in outcome) {
      await refresh({ notice: outcome.refresh });
      return;
    }
    if (outcome.done) done.textContent = outcome.done;
    sync();
  } },
  flash && flash !== SAVED ? notice(flash, { tone: "info" }) : null,
  lead,
  beside.some(Boolean) ? el("div", { class: "form-grid" }, nameField, beside) : nameField,
  sections,
  status,
  el("div", { class: "form-actions" }, deletion, el("div", { class: "form-actions-end" }, done, button)));
  tracker.attach(form);
  sync();
  return { form, tracker, isDirty: tracker.isDirty, status, nameInput, sync };
}
