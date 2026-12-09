// Ordered list of strings (command arguments and the like): one input per item, with add, remove and reorder.

import { el } from "../core/dom.js";
import { textInput } from "./form.js";

/**
 * @param {object} options
 * @param {string[]} [options.value]
 * @param {string} [options.itemLabel] accessible name of each input, numbered ("Argument 1")
 * @param {string} [options.placeholder]
 * @param {string} [options.addLabel]
 * @param {string} [options.emptyText] shown while the list is empty
 * @param {boolean} [options.keepEmpty] 空文字も保存する
 * @param {boolean} [options.required]
 * @param {boolean} [options.mono]
 * @param {string} [options.removeLabel]
 * @param {(input: HTMLInputElement, position: number) => { node: HTMLElement, setPosition?: (position: number) => void }} [options.renderInput] 入力欄と補助コントロールを配置する。行番号は 1 始まり。
 * @returns {{ node: HTMLElement, read: () => string[] }} `read()` keeps empty items only with keepEmpty
 */
export function listEditor({
  value = [], itemLabel = "Item", placeholder = "", addLabel = "Add", emptyText = "None.",
  keepEmpty = false, required = false, mono = true, removeLabel = "Remove", renderInput,
} = {}) {
  const items = [];
  const list = el("div", { class: "list-editor" });
  const empty = el("p", { class: "hint" }, emptyText);
  const changed = () => list.dispatchEvent(new Event("input", { bubbles: true }));

  const render = () => {
    items.forEach((item, index) => {
      item.input.setAttribute("aria-label", `${itemLabel} ${index + 1}`);
      item.setPosition?.(index + 1);
      item.up.disabled = index === 0;
      item.down.disabled = index === items.length - 1;
    });
    list.replaceChildren(...items.map((item) => item.node));
    empty.hidden = items.length > 0;
  };

  const move = (item, offset) => {
    const index = items.indexOf(item);
    const target = index + offset;
    if (target < 0 || target >= items.length) return;
    [items[index], items[target]] = [items[target], items[index]];
    render();
    changed();
  };

  const addItem = (text = "") => {
    const input = textInput(text, { placeholder, required }, { mono });
    const up = el("button", { class: "btn btn-sm", type: "button", "aria-label": "Move up" }, "↑");
    const down = el("button", { class: "btn btn-sm", type: "button", "aria-label": "Move down" }, "↓");
    const remove = el("button", { class: "btn btn-sm btn-quiet-danger", type: "button" }, removeLabel);
    const rendered = renderInput?.(input, items.length + 1);
    const item = {
      input, up, down, setPosition: rendered?.setPosition,
      node: el("div", { class: "list-editor-row" }, rendered?.node ?? input, up, down, remove),
    };
    up.addEventListener("click", () => move(item, -1));
    down.addEventListener("click", () => move(item, 1));
    remove.addEventListener("click", () => {
      items.splice(items.indexOf(item), 1);
      render();
      changed();
    });
    items.push(item);
    return item;
  };

  for (const text of value || []) addItem(String(text ?? ""));
  render();
  const add = el("button", { class: "btn btn-sm", type: "button" }, addLabel);
  add.addEventListener("click", () => {
    const item = addItem();
    render();
    changed();
    item.input.focus?.();
  });

  return {
    node: el("div", { class: "list-editor-wrap" }, list, empty, el("div", {}, add)),
    read: () => items.map((item) => item.input.value).filter((text) => keepEmpty || text !== ""),
  };
}
