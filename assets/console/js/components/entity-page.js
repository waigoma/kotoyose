// Searchable list and editor shell for configuration collections.
// `entityPage` draws the header, the list and the editor for `#/<route>/<name>` or `#/<route>/new`;
// `entityForm` is the editor inside that peek: Name, the page's sections, the error line, and the actions row with
// delete (two-step) and save. Both are API-free: pages pass what loading, saving and deleting do.

import { encodeSegment } from "../core/api.js";
import { append, el } from "../core/dom.js";
import { distinctTags, groupByTag, searchNames, sortNames, tagColor, UNTAGGED } from "../core/tag-view.js";
import { card } from "./card.js";
import { deleteControl } from "./confirm.js";
import { NEW, field, textInput, validateName } from "./form.js";
import { compactRow, listRow } from "./list.js";
import { pageHeader } from "./page.js";
import { createDirtyTracker, openPeek } from "./peek.js";
import { editorHeader, moreMenu } from "./settings-parts.js";
import { emptyState, errorLine, errorState, loadingState, notice } from "./states.js";

// Search survives the router rebuilding the page on selection changes.
const searchQueries = new Map();

/** Clear the saved search queries for all collection routes. */
export function resetTagViews() {
  searchQueries.clear();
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
 * Render a collection page and, for `#/<route>/<name>` or `#/<route>/new`, its editor.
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
 * @param {boolean} [options.split] mount the editor inline beside the list (default true)
 * @param {boolean} [options.autoSelect] select the first visible entry on wide split pages (default true)
 * @param {string} options.listTitle list card heading
 * @param {string} [options.listLabel] accessible name of the list
 * @param {(value: object) => string} [options.groupBy] section label for each list entry
 * @param {string} options.emptyText
 * @param {boolean} [options.emptyAction] offer the create link in the empty state
 * @param {(name: string, value: object) => object} [options.row] row options including optional aside, dot, and tooltipExtra (a promise of additional tooltip text) for compact rows
 * @param {Array<Node|null>} [options.notices] between the header and the list
 * @param {string|null} [options.tagKind] group entries by tags of this kind
 * @param {Record<string, string[]>|null} [options.tagsByName] those tags by entry name (null when they did not load)
 * @param {Node|null} [options.extra] after the list
 * @param {Array<Node|null>} [options.headerActions] page header actions placed before the create link
 * @param {string} [options.newClass] classes of the header's create link (a primary button by default)
 * @param {Array<Node|null>} [options.listActions] actions below search or in the list card head
 * @param {Node|null} [options.listHead] column headings over the rows; a grouped list with one then drops the card's
 *   own title and count (each group heading carries its count)
 * @param {object} [options.defaults] the value a new entry starts from
 * @param {(name: string, value: object) => object|Node|null} [options.badge] header badge of an existing entry's panel
 * @param {boolean} [options.showLoading] for an existing entry, show a loading panel while `editor` resolves; a
 *   failure offers Retry
 * @param {(args: { name: string, isNew: boolean, value: object, present: (panel: object) => void }) =>
 *   Promise<{ body: Node|Node[], isDirty?: () => boolean, hideHead?: boolean, badge?: object|Node|null }>} options.editor
 *   builds the panel body (usually an entityForm); it runs after the list is drawn. `present(panel)` shows a rebuilt
 *   panel later (after reloading the entry) with the same title.
 */
export async function entityPage(main, context, options) {
  const {
    route, title, subtitle, newLabel, singular, items = {}, listTitle, listLabel = `${title} list`, emptyText,
    emptyAction = false, ordered = false, row = () => ({}), notices = [], tagKind = null, tagsByName = null, extra = null, headerActions = [],
    split = true, autoSelect = true, listActions = [], listHead = null, groupBy = null, defaults = {}, badge = () => null, showLoading = false, editor, newClass = "btn btn-primary",
  } = options;
  const selected = context.rest?.[0] || null;
  const names = ordered ? Object.keys(items) : sortNames(Object.keys(items));
  const newLink = (className) => el("a", { class: className, href: entityHash(route, NEW) }, newLabel);
  const back = `#/${route}`;
  const tagged = tagKind && distinctTags(Object.fromEntries(names.map((name) => [name, tagsByName?.[name]]))).length > 0;
  const rowCache = new Map();
  const rowFor = (name, section) => {
    const key = JSON.stringify([section, name]);
    if (rowCache.has(key)) return rowCache.get(key);
    const props = { title: name, ...row(name, items[name] || {}), href: entityHash(route, name), selected: name === selected };
    const tooltip = typeof props.sub === "string" ? props.sub : props.sub?.textContent ?? null;
    const node = split ? compactRow({ ...props, tooltip }) : listRow(props);
    if (split && props.tooltipExtra) {
      props.tooltipExtra.then((extra) => {
        if (extra) node.setAttribute("title", [tooltip, extra].filter(Boolean).join(" · "));
      });
    }
    rowCache.set(key, node);
    return node;
  };
  const rows = (entries, section) => el("div", { class: "rows" }, entries.map((name) => rowFor(name, section)));
  const listBody = (visible) => {
    if (!names.length) return emptyState(emptyText, split || emptyAction ? newLink("btn btn-sm") : null);
    if (!visible.length) return emptyState("No matches.");
    if (groupBy) {
      const groups = new Map();
      for (const name of visible) {
        const group = groupBy(items[name]);
        if (!groups.has(group)) groups.set(group, []);
        groups.get(group).push(name);
      }
      return [...groups].map(([group, entries]) => el("section", { class: "tag-group", "aria-label": group },
        groupHeading(group, entries.length), rows(entries, group)));
    }
    if (!tagged) return rows(visible);
    return groupByTag(visible, tagsByName).map(({ tag, names: entries }) => {
      const heading = el("h3", { class: "tag-heading" }, `# ${tag === UNTAGGED ? "untagged" : tag}`);
      heading.style.color = tagColor(tag).fg;
      return el("section", { class: "tag-group", "aria-label": tag }, heading, rows(entries, tag));
    });
  };
  const query = searchQueries.get(route) ?? "";
  const visible = searchNames(names, query);
  const listSlot = el("div", { class: "entity-list" }, listBody(visible));
  const search = el("input", {
    class: "input entity-search", type: "search", value: query, "aria-label": `Search ${title}`,
    placeholder: split ? `Search ${title.toLowerCase()}…` : null,
    oninput: () => {
      const next = search.value;
      searchQueries.set(route, next);
      listSlot.replaceChildren(...[listBody(searchNames(names, next))].flat());
    },
  });
  const bare = Boolean(listHead && groupBy);
  const detailPane = split ? el("section", { class: "entity-detail-pane" },
    selected ? el("a", { class: "detail-back", href: back }, `← ${title}`) : null,
    !selected && !names.length ? emptyState("Nothing here yet", newLink("btn btn-sm")) : null) : null;
  const content = split
    ? el("div", { class: selected ? "entity-split has-selection" : "entity-split" },
      el("nav", { class: "entity-list-pane", "aria-label": listLabel }, search, listActions, listSlot), detailPane)
    : card({
      title: bare ? null : listTitle, count: bare ? null : names.length, actions: listActions,
      ariaLabel: listLabel, flush: true,
      body: [tagged ? search : null, names.length ? listHead : null, listSlot],
    });
  append(main, [pageHeader({ title, subtitle, actions: [...headerActions, newLink(newClass)] }), notices, content, extra]);
  if (!selected) {
    if (split && autoSelect && visible.length && typeof matchMedia === "function" && matchMedia("(min-width: 960px)").matches) {
      const first = listSlot.querySelector("a");
      location.replace(first.getAttribute("href"));
    }
    return;
  }

  const onClose = () => { location.hash = back; };
  const isNew = selected === NEW;
  const value = isNew ? defaults : items[selected];
  const head = isNew
    ? { title: newLabel, titleMono: false, badge: null }
    : { title: selected, titleMono: true, badge: value ? badge(selected, value) : null };
  if (!value) {
    openPeek({ ...head, mount: detailPane, body: errorState(`No ${singular} named "${selected}".`), onClose });
    return;
  }
  const present = (panel) => {
    openPeek({ ...head, mount: detailPane, hideHead: panel.hideHead, ...(panel.badge !== undefined ? { badge: panel.badge } : {}), body: panel.body, onClose,
      isDirty: panel.isDirty || null });
  };
  const show = async () => {
    if (showLoading && !isNew) openPeek({ ...head, mount: detailPane, body: loadingState(), onClose });
    let panel;
    try {
      panel = await editor({ name: selected, isNew, value, present });
    } catch (error) {
      if (!main.isConnected) return;
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => { show(); } }, "Retry");
      openPeek({ ...head, mount: detailPane, body: errorState(error.message, retry), onClose });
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
 * @param {boolean} [options.requireChanges] keep the save button disabled until something changed (defaults to true for header layout)
 * @param {(() => boolean)|null} [options.isChanged] value-based dirty check (createDirtyTracker `isChanged`); a changed
 *   Name always counts
 * @param {(name: string) => Promise<{ hash?: string, refresh?: string|null, done?: string }|void>} options.save
 *   called with the validated name (new, renamed or unchanged); its result says what happens next: `hash` navigates,
 *   `refresh` re-renders the page with that notice, `done` shows a status next to the button. A thrown error is shown
 *   in the form.
 * @param {(() => Promise<unknown>)|null} [options.remove] deletes the entry; the panel then goes back to `back`
 * @param {string} options.back the list hash
 * @param {(options?: { notice?: string|null }) => Promise<unknown>} [options.refresh] the page's context.refresh
 * @param {"classic"|"header"} [options.layout] place the name and actions in the editor header
 * @param {{badge?: Node, description?: HTMLInputElement, tags?: Node, status?: Node}|null} [options.header] header content: `badge` beside the name, the rest below it
 * @param {Array<{label: string, onSelect: () => void|Promise<void>, danger?: boolean, confirmLabel?: string}>} [options.menuItems]
 *   actions preceding Delete in the header menu
 * @param {string} [options.className] extra form classes
 * @returns {{ form: HTMLFormElement, tracker: ReturnType<typeof createDirtyTracker>, isDirty: () => boolean,
 *   status: HTMLElement, nameInput: HTMLInputElement, sync: () => void, hideHead?: true }}
 */
export function entityForm({
  name, nameLabel = "Name", validate = validateName, renamable = false, namePlaceholder = null, nameHint = null, beside = [], sections, lead = [], notice: flash = null,
  layout = "classic", requireChanges = layout === "header", isChanged = null, save, remove = null, removeLabel = "Delete", back, refresh = async () => {}, className = "",
  header = null, menuItems = [],
}) {
  const isNew = name === null;
  const inHeader = layout === "header";
  const nameInput = textInput(isNew ? "" : name, {
    required: true, disabled: !isNew && !renamable, "aria-label": nameLabel, placeholder: namePlaceholder,
  });
  const nameField = field(nameLabel, nameInput, { hint: nameHint ? el("span", { class: "hint" }, nameHint) : null });
  const nameChanged = () => !isNew && nameInput.value.trim() !== name;
  const tracker = createDirtyTracker(null, { isChanged: isChanged ? () => nameChanged() || isChanged() : null });
  const status = errorLine();
  const done = el("p", { class: "hint form-status", role: "status" }, flash === SAVED ? flash : null);
  const button = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create" : inHeader ? "Save" : "Save changes");
  const unsaved = inHeader ? el("span", { class: "unsaved", role: "status" }, "Unsaved") : null;
  let busy = false;
  const sync = () => {
    const dirty = tracker.isDirty();
    button.disabled = busy || (requireChanges && !isNew && !dirty);
    if (dirty) done.textContent = "";
    if (unsaved) {
      if (dirty) unsaved.removeAttribute("hidden");
      else unsaved.setAttribute("hidden", "");
    }
  };
  tracker.onChange(sync);
  const setBusy = (value) => { busy = value; sync(); };
  const deletion = inHeader || isNew || !remove ? null : deleteControl({
    label: removeLabel,
    onDelete: remove,
    status,
    backHash: back,
    onDeleted: () => tracker.release(),
    setBusy,
  });
  const headerBlock = inHeader ? (() => {
    const nameSlot = el("div", {}, isNew ? nameInput : el("h2", { class: "editor-name mono" }, name));
    const actions = [...menuItems];
    if (renamable && !isNew) actions.unshift({
      label: "Rename",
      onSelect: () => {
        nameSlot.replaceChildren(nameInput);
        nameInput.focus();
      },
    });
    if (remove && !isNew) actions.push({
      label: removeLabel,
      danger: true,
      setBusy,
      onStatus: (message) => { status.textContent = message; },
      onSelect: async () => {
        await remove();
        tracker.release();
        location.hash = back;
      },
    });
    return editorHeader({ ...header, name: nameSlot, actions: [
      done, unsaved, button, !isNew && actions.length ? moreMenu(actions) : null,
    ] });
  })() : null;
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
  headerBlock,
  inHeader ? status : null,
  flash && flash !== SAVED ? notice(flash, { tone: "info" }) : null,
  lead,
  inHeader ? beside : beside.some(Boolean) ? el("div", { class: "form-grid" }, nameField, beside) : nameField,
  sections,
  inHeader ? null : status,
  inHeader ? null : el("div", { class: "form-actions" }, deletion, el("div", { class: "form-actions-end" }, done, button)));
  tracker.attach(form);
  sync();
  return { form, tracker, isDirty: tracker.isDirty, status, nameInput, sync, ...(inHeader ? { hideHead: true } : {}) };
}
