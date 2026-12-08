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
  const add = el("button", { class: "btn btn-icon tag-add", type: "button", "aria-label": "Add tag", title: "Add tag", onclick: () => {
    input.value = "";
    editor.replaceChildren(input, ...(datalist ? [datalist] : []));
    input.focus();
  } }, "+");
  const editor = el("span", {}, add);
  const changed = () => node.dispatchEvent(new Event("change", { bubbles: true }));
  function render() {
    add.className = values.length ? "btn btn-icon tag-add" : "btn btn-sm tag-add tag-add--empty";
    add.textContent = values.length ? "+" : "+ Tags";
    const removeButtons = [];
    const badges = values.map((tag, index) => {
      const { bg, fg } = tagColor(tag);
      const remove = error ? null : el("button", {
        class: "btn btn-sm", type: "button", "aria-label": `Remove tag ${tag}`,
        onclick: () => {
          values.splice(index, 1);
          const remaining = render();
          (remaining[index] ?? remaining.at(-1) ?? add).focus();
          changed();
        },
      }, "✕");
      removeButtons.push(remove);
      return el("span", { class: "tag-chip", style: `--tag-bg:${bg};--tag-fg:${fg}` }, `# ${tag}`, remove);
    });
    chips.replaceChildren(...badges, ...(error ? [] : [editor]));
    return removeButtons;
  }
  for (const type of ["input", "change"]) {
    input.addEventListener(type, (event) => event.stopPropagation());
  }
  input.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    const tag = input.value.trim();
    editor.replaceChildren(add);
    if (event.key === "Enter" && tag && !values.includes(tag)) {
      values.push(tag);
      render();
      changed();
    }
    add.focus();
  });
  render();
  const read = () => [...values];
  const isChanged = () => !error && JSON.stringify(values) !== JSON.stringify(saved);
  return {
    node,
    read,
    isChanged,
    async save(target = name) {
      if (!isChanged()) return;
      const sent = read();
      saved = await saveTags(kind, target, sent);
      if (JSON.stringify(values) === JSON.stringify(sent)) {
        values = [...saved];
        render();
      }
    },
  };
}
