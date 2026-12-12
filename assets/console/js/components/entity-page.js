// Searchable list and editor shell for configuration collections.
// `entityPage` draws the header, the list and the editor for `#/<route>/<name>` or `#/<route>/new`;
// `entityForm` draws the shared editor header above the page's sections. Both are API-free:
// pages pass what loading, saving and deleting do.

import { encodeSegment } from "../core/api.js";
import { append, el } from "../core/dom.js";
import { forgetScrollPositions, keepScrollPosition } from "../core/scroll-memory.js";
import { distinctTags, groupByTag, searchNames, sortNames, tagColor, UNTAGGED } from "../core/tag-view.js";
import { NEW, textInput, validateName } from "./form.js";
import { compactRow } from "./list.js";
import { pageHeader } from "./page.js";
import { createDirtyTracker, openPeek } from "./peek.js";
import { editorHeader, moreMenu } from "./settings-parts.js";
import { emptyState, errorLine, errorState, loadingState, notice } from "./states.js";

// Search and the list's scroll position survive the router rebuilding the page on selection changes.
const searchQueries = new Map();

/** Clear the saved search queries and list positions for all collection routes. */
export function resetTagViews() {
  searchQueries.clear();
  forgetScrollPositions();
}

// How long a newly selected entry may load before its panel says "Loading…"; until then the previous entry stays.
const LOADING_DELAY_MS = 300;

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
 * @param {boolean} [options.autoSelect] select the first visible entry on wide pages (default true)
 * @param {string} [options.listLabel] accessible name of the list
 * @param {(name: string, value: object) => string} [options.searchText] searchable text for an entry (defaults to its name)
 * @param {(value: object) => string} [options.groupBy] section label for each list entry
 * @param {string} options.emptyText
 * @param {(name: string, value: object) => object} [options.row] row options including optional secondary line, aside, dot, tooltip (defaults to the secondary line's text), and tooltipExtra (a promise of additional tooltip text) for compact rows
 * @param {Array<Node|null>} [options.notices] between the header and the list
 * @param {string|null} [options.tagKind] group entries by tags of this kind
 * @param {Record<string, string[]>|null} [options.tagsByName] those tags by entry name (null when they did not load)
 * @param {Node|null} [options.extra] content between the notices and the panes
 * @param {Array<Node|null>} [options.headerActions] page header actions placed before the create link
 * @param {string} [options.newClass] classes of the header's create link (a primary button by default)
 * @param {Array<Node|null>} [options.listActions] actions below search
 * @param {object} [options.defaults] the value a new entry starts from
 * @param {(config: object) => unknown} [options.collection] where the list comes from in a later navigation's
 *   configuration (defaults to `config[route]`); when it differs from the drawn list, `select` asks for a full render
 * @param {boolean} [options.showLoading] for an existing entry, show a loading panel while `editor` resolves; a
 *   failure offers Retry
 * @param {(args: { name: string, isNew: boolean, value: object, present: (panel: object) => void }) =>
 *   Promise<{ body: Node|Node[], isDirty?: () => boolean }>} options.editor
 *   builds the panel body (usually an entityForm); it runs after the list is drawn. `present(panel)` shows a rebuilt
 *   panel later (after reloading the entry) with the same title.
 * @returns {Promise<{ select: (context: object) => Promise<boolean> } | null>} the drawn page. The router calls
 *   `select` for a move to another entry of the same page: the header and the list stay, and only the selection mark
 *   and the editor change. It resolves false when the list itself changed, so the page has to be drawn again.
 */
export async function entityPage(main, context, options) {
  const {
    route, title, subtitle, newLabel, singular, items = {}, listLabel = `${title} list`, emptyText,
    ordered = false, row = () => ({}), notices = [], tagKind = null, tagsByName = null, extra = null, headerActions = [],
    autoSelect = true, listActions = [], groupBy = null, defaults = {}, showLoading = false, editor, newClass = "btn btn-primary",
    searchText = (name) => name, collection = (config) => config?.[route],
  } = options;
  // A newer navigation started while this page was loading: leave the page to that one.
  if (context.isCurrent?.() === false) return null;
  const listed = JSON.stringify(collection(context.config) ?? {});
  const names = ordered ? Object.keys(items) : sortNames(Object.keys(items));
  const newLink = (className) => el("a", { class: className, href: entityHash(route, NEW) }, newLabel);
  const back = `#/${route}`;
  const tagged = tagKind && distinctTags(Object.fromEntries(names.map((name) => [name, tagsByName?.[name]]))).length > 0;
  const view = { selected: null };
  const rowCache = new Map();
  const rowFor = (name, section) => {
    const key = JSON.stringify([section, name]);
    if (rowCache.has(key)) return rowCache.get(key);
    const props = { title: name, ...row(name, items[name] || {}), href: entityHash(route, name), selected: name === view.selected };
    const sub = props.sub ?? props.secondary;
    const tooltip = props.tooltip ?? (typeof sub === "string" ? sub : sub?.textContent ?? null);
    const node = compactRow({ ...props, tooltip });
    if (props.tooltipExtra) {
      props.tooltipExtra.then((extra) => {
        if (extra) node.setAttribute("title", [tooltip, extra].filter(Boolean).join(" · "));
      });
    }
    rowCache.set(key, node);
    return node;
  };
  const rows = (entries, section) => el("div", { class: "rows" }, entries.map((name) => rowFor(name, section)));
  const listBody = (visible) => {
    if (!names.length) return emptyState(emptyText, newLink("btn btn-sm"));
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
  const matchingNames = (query) => searchNames(names, query, (name) => searchText(name, items[name]));
  const listSlot = el("div", { class: "entity-list" }, listBody(matchingNames(query)));
  const search = el("input", {
    class: "input entity-search", type: "search", value: query, "aria-label": `Search ${title}`,
    placeholder: `Search ${title.toLowerCase()}…`,
    oninput: () => {
      const next = search.value;
      searchQueries.set(route, next);
      listSlot.replaceChildren(...[listBody(matchingNames(next))].flat());
    },
  });
  // The detail pane keeps its node across selections: the lead (back link or empty state) and the editor change.
  const lead = el("div", { class: "entity-detail-lead" });
  const detailPane = el("section", { class: "entity-detail-pane" }, lead);
  const listPane = el("nav", { class: "entity-list-pane", "aria-label": listLabel },
    el("div", { class: "entity-list-search" }, search, listActions), listSlot);
  const restoreListScroll = keepScrollPosition(listPane, `list:${route}`);
  const content = el("div", { class: "entity-split" }, listPane, detailPane);
  main.classList.add("main--split");
  extra?.classList?.add("entity-split-extra");
  const noticeSlot = notices.some(Boolean) ? el("div", { class: "entity-split-notices" }, notices) : null;
  append(main, [pageHeader({ title, subtitle, actions: [...headerActions, newLink(newClass)] }), noticeSlot, extra, content]);
  restoreListScroll();

  /** Show `entry` (a name, NEW or null) as the selected one: its list mark, the pane around it and its classes. */
  const markSelection = (entry) => {
    content.className = entry ? "entity-split has-selection" : "entity-split";
    lead.replaceChildren(...[
      entry ? el("a", { class: "detail-back", href: back }, `← ${title}`) : null,
      !entry && !names.length ? emptyState("Nothing here yet", newLink("btn btn-sm")) : null,
    ].filter(Boolean));
  };
  let showing = 0;
  /** Select `entry` and open its editor. `waitBeforeLoading` keeps the previous editor up while a quick one loads. */
  const showEntry = async (entry, { waitBeforeLoading }) => {
    const ticket = ++showing;
    view.selected = entry;
    const current = entry ? entityHash(route, entry) : null;
    for (const node of rowCache.values()) {
      if (node.getAttribute("href") === current) node.setAttribute("aria-current", "page");
      else node.removeAttribute("aria-current");
    }
    if (!entry) {
      markSelection(null);
      // Only a shown row counts: an empty list holds a "create" link instead.
      const hasRows = [...rowCache.values()].some((node) => node.isConnected);
      if (autoSelect && hasRows && typeof matchMedia === "function" && matchMedia("(min-width: 960px)").matches) {
        location.replace(listSlot.querySelector("a").getAttribute("href"));
      }
      return;
    }
    const isCurrent = () => ticket === showing && main.isConnected && context.isCurrent?.() !== false;
    const onClose = () => { location.hash = back; };
    const isNew = entry === NEW;
    const value = isNew ? defaults : items[entry];
    const head = isNew ? { title: newLabel, titleMono: false } : { title: entry, titleMono: true };
    // Everything about the new entry goes up at once, so the pane never shows half of it.
    const open = (panel) => {
      if (!isCurrent()) return;
      markSelection(entry);
      openPeek({ ...head, mount: detailPane, onClose, ...panel });
    };
    if (!value) {
      open({ body: errorState(`No ${singular} named "${entry}".`) });
      return;
    }
    const present = (panel) => open({ hideHead: true, body: panel.body, isDirty: panel.isDirty || null });
    const loading = () => open({ hideHead: true, body: loadingState() });
    let timer = null;
    if (showLoading && !isNew) {
      if (waitBeforeLoading) timer = setTimeout(loading, LOADING_DELAY_MS);
      else loading();
    }
    let panel;
    try {
      panel = await editor({ name: entry, isNew, value, present });
    } catch (error) {
      clearTimeout(timer);
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => {
        showEntry(entry, { waitBeforeLoading: false });
      } }, "Retry");
      open({ body: errorState(error.message, retry) });
      return;
    }
    clearTimeout(timer);
    if (panel) present(panel);
  };
  await showEntry(context.rest?.[0] || null, { waitBeforeLoading: false });
  return {
    async select(next) {
      if (JSON.stringify(collection(next.config) ?? {}) !== listed) return false;
      // The page's own closures read the context it was drawn with: give them this navigation's query and notice.
      Object.assign(context, next);
      await showEntry(next.rest?.[0] || null, { waitBeforeLoading: true });
      return true;
    },
  };
}

/**
 * The editor form of one entry. One createDirtyTracker decides whether there are unsaved edits; a save that
 * navigates or a delete releases it first, so leaving does not ask to discard.
 * @param {object} options
 * @param {string|null} options.name the saved name; null for a new entry
 * @param {string} [options.title] display title for a saved entry with a separate identifier
 * @param {string} [options.nameLabel] label for the entity identifier
 * @param {typeof validateName} [options.validate] validator for the entity identifier
 * @param {boolean} [options.renamable] an existing entry's Name can be edited (rename on save)
 * @param {string} [options.namePlaceholder]
 * @param {Array<Node|Node[]|null>} options.sections the rest of the form, in order
 * @param {Array<Node|null>} [options.lead] notices above everything
 * @param {string|null} [options.notice] the page's `context.notice`: "Saved." shows next to the button, any other
 *   text as a note at the top
 * @param {(() => boolean)|null} [options.isChanged] value-based dirty check (createDirtyTracker `isChanged`); a changed
 *   Name always counts
 * @param {(name: string) => Promise<{ hash?: string, refresh?: string|null, done?: string }|void>} options.save
 *   called with the validated name (new, renamed or unchanged); its result says what happens next: `hash` navigates,
 *   `refresh` re-renders the page with that notice, `done` shows a status next to the button. A thrown error is shown
 *   in the form.
 * @param {(() => Promise<unknown>)|null} [options.remove] deletes the entry; the panel then goes back to `back`
 * @param {string} options.back the list hash
 * @param {(options?: { notice?: string|null }) => Promise<unknown>} [options.refresh] the page's context.refresh
 * @param {{badge?: Node, description?: HTMLTextAreaElement, tags?: ReturnType<typeof import("./tags-field.js").tagChips>, status?: Node}|null} [options.header] header content: badge and tags beside the name, followed by description and status
 * @param {Array<{label: string, onSelect: () => void|Promise<void>, danger?: boolean, confirmLabel?: string}>} [options.menuItems]
 *   actions preceding Delete in the header menu
 * @param {string} [options.className] extra form classes
 * @returns {{ form: HTMLFormElement, tracker: ReturnType<typeof createDirtyTracker>, isDirty: () => boolean,
 *   status: HTMLElement, nameInput: HTMLInputElement, sync: () => void }}
 */
export function entityForm({
  name, title, nameLabel = "Name", validate = validateName, renamable = false, namePlaceholder = nameLabel, sections, lead = [], notice: flash = null,
  isChanged = null, save, remove = null, removeLabel = "Delete", back, refresh = async () => {}, className = "",
  header = null, menuItems = [],
}) {
  const isNew = name === null;
  const nameInput = textInput(isNew ? "" : name, {
    required: true, disabled: !isNew && !renamable, "aria-label": nameLabel, placeholder: namePlaceholder,
  });
  const nameChanged = () => !isNew && nameInput.value.trim() !== name;
  const tags = header?.tags;
  const tracker = createDirtyTracker(null, {
    isChanged: () => nameChanged() || isChanged?.() || tags?.isChanged(),
    trackEvents: !isChanged,
  });
  tags?.node.addEventListener("tagchange", tracker.notify);
  const status = errorLine();
  const done = el("p", { class: "hint form-status", role: "status" }, flash === SAVED ? flash : null);
  const button = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create" : "Save");
  const unsaved = el("span", { class: "unsaved", role: "status" }, "Unsaved");
  let busy = false;
  const sync = () => {
    const dirty = tracker.isDirty();
    button.disabled = busy || (!isNew && !dirty);
    if (dirty) done.textContent = "";
    unsaved.hidden = !dirty;
  };
  tracker.onChange(sync);
  const setBusy = (value) => { busy = value; sync(); };
  const nameSlot = el("div", {}, isNew ? nameInput : el("h2", { class: title == null ? "editor-name mono" : "editor-name" }, title ?? name));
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
  const headerBlock = editorHeader({ ...header, tags: tags?.node, name: nameSlot, status: [header?.status, status], actions: [
    done, unsaved, button, !isNew && actions.length ? moreMenu(actions) : null,
  ] });
  const form = el("form", { class: className ? `form ${className}` : "form", onsubmit: async (event) => {
    event.preventDefault();
    if (button.disabled) return;
    const target = validate(nameInput.value, isNew || nameChanged());
    if (target.error) {
      status.textContent = target.error;
      return;
    }
    busy = true;
    tags?.commitDraft();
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
  flash && flash !== SAVED ? notice(flash, { tone: "info" }) : null,
  lead,
  sections);
  tracker.attach(form);
  // A collapsed <details> hides its invalid controls from the browser's focus; open it so the message has a target.
  form.addEventListener("invalid", (event) => {
    for (let node = event.target?.parentElement; node && node !== form; node = node.parentElement) {
      if (node.tagName === "DETAILS") node.open = true;
    }
  }, true);
  sync();
  return { form, tracker, isDirty: tracker.isDirty, status, nameInput, sync };
}
