// The tags of one entity: an editable list in its form, saved with PUT /admin/tags/{kind}/{name} after the entity itself.
// The Console keeps no tag rules: the server normalizes what it stores, and the field shows the list it sends back.

import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { tagColor } from "../core/tag-view.js";
import { textInput } from "./form.js";

/** Load the tag index for editors that use multiple resource kinds. */
export async function loadTags() {
  try {
    const data = await api.tags();
    return { tags: data?.tags, error: null };
  } catch (error) {
    return { tags: null, error: error.message };
  }
}

/**
 * GET /admin/tags, narrowed to one kind.
 * @returns {Promise<{ byName: Record<string, string[]>|null, error: string|null }>} `byName` is null when the list
 *   failed to load; the tags field then shows the error and saves nothing
 */
export async function loadTagsByName(kind) {
  const { tags, error } = await loadTags();
  const byName = tags?.[kind];
  return { byName: error ? null : byName && typeof byName === "object" ? byName : {}, error };
}

async function saveTags(kind, target, values) {
  try {
    const stored = await api.putTags(kind, target, values);
    return Array.isArray(stored?.tags) ? [...stored.tags] : values;
  } catch (failure) {
    throw new Error(`Saved, but the tags were not saved: ${failure.message}`);
  }
}

let nextSuggestionsId = 0;

/** Edit tags as chips. Save changes under the target name after saving the entity. */
export function tagChips(kind, name, tags = [], { error = null, suggestions = [] } = {}) {
  let saved = [...tags];
  let values = [...saved];
  const chips = el("div", { class: "tag-chips" });
  const node = el("div", { role: "group", "aria-label": "Tags" }, chips,
    error ? el("p", { class: "hint" }, `Tags could not be loaded: ${error}`) : null);
  const listId = suggestions.length ? `tag-suggestions-${++nextSuggestionsId}` : null;
  const input = textInput("", { "aria-label": "New tag", list: listId }, { mono: false });
  const datalist = listId ? el("datalist", { id: listId },
    [...new Set(suggestions)].map((tag) => el("option", { value: tag }))) : null;
  let editing = false;
  const add = el("button", { type: "button", onclick: () => {
    editing = true;
    input.value = "";
    editor.replaceChildren(input, ...(datalist ? [datalist] : []));
    input.focus();
  } }, "+");
  const editor = el("span", {}, add);
  const changed = () => node.dispatchEvent(new Event("tagchange"));
  const draftTag = () => {
    const tag = editing ? input.value.trim() : "";
    return tag && !values.includes(tag) ? tag : null;
  };
  function syncAdd() {
    const label = values.length ? "Add tag" : "Add tags";
    add.className = values.length ? "btn btn-icon tag-add" : "btn btn-sm tag-add tag-add--empty";
    add.textContent = values.length ? "+" : "+ Tags";
    add.setAttribute("aria-label", label);
    add.setAttribute("title", label);
  }
  function chip(tag, index) {
    const { bg, fg } = tagColor(tag);
    const remove = error ? null : el("button", {
      class: "btn btn-sm", type: "button", "aria-label": `Remove tag ${tag}`,
      onclick: () => {
        values.splice(index, 1);
        const remaining = render();
        (remaining[index]?.remove ?? remaining.at(-1)?.remove ?? add).focus();
        changed();
      },
    }, "✕");
    return { node: el("span", { class: "tag-chip", style: `--tag-bg:${bg};--tag-fg:${fg}` }, `# ${tag}`, remove), remove };
  }
  function render() {
    syncAdd();
    const badges = values.map(chip);
    chips.replaceChildren(...badges.map((badge) => badge.node), ...(error ? [] : [editor]));
    return badges;
  }
  function closeDraft() {
    editing = false;
    editor.replaceChildren(add);
  }
  function commitDraft() {
    if (!editing) return;
    const tag = draftTag();
    closeDraft();
    if (tag) {
      const index = values.push(tag) - 1;
      editor.before(chip(tag, index).node);
      syncAdd();
    }
    changed();
  }
  for (const type of ["input", "change"]) {
    input.addEventListener(type, (event) => {
      event.stopPropagation();
      changed();
    });
  }
  input.addEventListener("blur", commitDraft);
  input.addEventListener("keydown", (event) => {
    if (event.isComposing || (event.key !== "Enter" && event.key !== "Escape")) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Enter") commitDraft();
    else {
      closeDraft();
      changed();
    }
    add.focus();
  });
  render();
  const read = () => {
    const tag = draftTag();
    return tag ? [...values, tag] : [...values];
  };
  const isChanged = () => !error && JSON.stringify(read()) !== JSON.stringify(saved);
  return {
    node,
    read,
    isChanged,
    commitDraft,
    async save(target = name) {
      commitDraft();
      if (!isChanged()) return;
      const sent = read();
      saved = await saveTags(kind, target, sent);
      if (!editing && JSON.stringify(values) === JSON.stringify(sent)) {
        values = [...saved];
        render();
      }
    },
  };
}
