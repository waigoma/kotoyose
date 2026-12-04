// Filter chips, "Group by tag" and the Name / Tag sort above an entity list. The list itself is drawn by entityPage
// from the state this reports; the tag rules (filter, group, sort) live in core/tag-view.js.

import { el } from "../core/dom.js";
import { distinctTags, TAG_SORT_KEY } from "../core/tag-view.js";
import { segmentedControl } from "./form.js";

const SORT_OPTIONS = [
  { value: TAG_SORT_KEY.NAME, label: "Name" },
  { value: TAG_SORT_KEY.TAG, label: "Tag" },
];

const pressed = (on) => (on ? "true" : "false");

/**
 * @param {object} options
 * @param {Record<string, string[]>|null} options.tagsByName the tags of one kind, by entry name
 * @param {{ tags: string[], group: boolean, sort: string }} [options.view] the view to start from (a redraw restores it);
 *   tags the entries no longer carry are dropped
 * @param {(view: { tags: string[], group: boolean, sort: string }) => void} options.onChange called after every change
 * @returns {{ node: HTMLElement, view: { tags: string[], group: boolean, sort: string } }} `view` is the state the
 *   controls start in, after dropping tags that no longer exist
 */
export function tagControls({ tagsByName = null, view: initial = null, onChange = () => {} } = {}) {
  const known = distinctTags(tagsByName);
  let view = {
    tags: (initial?.tags ?? []).filter((tag) => known.includes(tag)),
    group: initial?.group ?? false,
    sort: initial?.sort ?? TAG_SORT_KEY.NAME,
  };
  const start = { ...view, tags: [...view.tags] };
  const update = (next) => {
    view = next;
    onChange({ ...view, tags: [...view.tags] });
  };

  const chips = known.map((tag) => {
    const chip = el("button", { class: "chip chip-toggle", type: "button", "aria-pressed": pressed(view.tags.includes(tag)) }, tag);
    chip.addEventListener("click", () => {
      const on = !view.tags.includes(tag);
      chip.setAttribute("aria-pressed", pressed(on));
      update({ ...view, tags: on ? [...view.tags, tag] : view.tags.filter((known) => known !== tag) });
    });
    return chip;
  });
  const group = el("button", { class: "chip chip-toggle", type: "button", "aria-pressed": pressed(view.group) }, "Group by tag");
  group.addEventListener("click", () => {
    const on = !view.group;
    group.setAttribute("aria-pressed", pressed(on));
    update({ ...view, group: on });
  });
  const sort = segmentedControl({
    label: "Sort by", options: SORT_OPTIONS, value: view.sort,
    onChange: (key) => update({ ...view, sort: key }),
  });

  return {
    view: start,
    node: el("div", { class: "tag-controls" },
      el("div", { class: "chips", role: "group", "aria-label": "Filter by tag" }, chips),
      el("div", { class: "inline-actions" }, group, sort)),
  };
}
