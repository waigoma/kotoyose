// The tags of one entity: an editable list in its form, saved with PUT /admin/tags/{kind}/{name} after the entity itself.
// The Console keeps no tag rules: the server normalizes what it stores, and the field shows the list it sends back.

import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { fieldGroup } from "./form.js";
import { listEditor } from "./list-editor.js";

/**
 * GET /admin/tags, narrowed to one kind.
 * @returns {Promise<{ byName: Record<string, string[]>|null, error: string|null }>} `byName` is null when the list
 *   failed to load; the tags field then shows the error and saves nothing
 */
export async function loadTagsByName(kind) {
  try {
    const data = await api.tags();
    const byName = data?.tags?.[kind];
    return { byName: byName && typeof byName === "object" ? byName : {}, error: null };
  } catch (error) {
    return { byName: null, error: error.message };
  }
}

/**
 * The tags field of one entity.
 * @param {string} kind the tag kind: mcp, prompt, skill, toolset or alias
 * @param {string|null} name the saved name; null for a new entity
 * @param {string[]} tags the tags the server holds for it
 * @param {object} [options]
 * @param {string|null} [options.error] why the tag list failed to load; the field is then read-only and never saves
 * @returns {{ node: HTMLElement, read: () => string[], isChanged: () => boolean, save: (target?: string) => Promise<void> }}
 *   `save(target)` runs after the entity was saved under `target`; a rejected save carries the server's text
 */
export function tagsField(kind, name, tags = [], { error = null } = {}) {
  let saved = [...tags];
  let editor = null;
  const holder = el("div", { class: "tags-field" });
  const mount = (values) => {
    editor = listEditor({
      value: values, itemLabel: "Tag", placeholder: "e.g. prod", addLabel: "+ add tag", emptyText: "No tags.", mono: false,
    });
    holder.replaceChildren(editor.node);
  };
  if (error) holder.replaceChildren(el("p", { class: "hint" }, `Tags could not be loaded: ${error}`));
  else mount(saved);
  const read = () => (error ? [...saved] : editor.read());
  const isChanged = () => !error && JSON.stringify(read()) !== JSON.stringify(saved);
  return {
    node: fieldGroup("Tags", holder, { hint: error ? null : el("span", { class: "hint" }, "The server stores tags in its own form and shows them back here.") }),
    read,
    isChanged,
    async save(target = name) {
      if (!isChanged()) return;
      let stored;
      try {
        stored = await api.putTags(kind, target, read());
      } catch (failure) {
        throw new Error(`Saved, but the tags were not saved: ${failure.message}`);
      }
      saved = Array.isArray(stored?.tags) ? [...stored.tags] : read();
      mount(saved);
    },
  };
}
