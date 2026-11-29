import { api } from "../api.js";
import { el } from "../dom.js";
import { field } from "../library.js";
import { timeLabel } from "../format.js";
import { resourcePage, textField } from "../resource-editor.js";

function candidatesField(value, names) {
  const order = [...new Set([...(value || []), ...names])];
  const selected = new Set(value || []);
  const list = el("div", { class: "stack" });
  const render = () => list.replaceChildren(...order.map((name, index) => {
    const checkbox = el("input", { type: "checkbox", checked: selected.has(name), onchange: () => {
      if (checkbox.checked) selected.add(name); else selected.delete(name);
    } });
    const move = (offset) => {
      [order[index], order[index + offset]] = [order[index + offset], order[index]];
      render();
      list.dispatchEvent(new Event("input", { bubbles: true }));
    };
    return el("div", { class: "inline-form" }, el("label", {}, checkbox, " ", name),
      el("button", { type: "button", class: "btn btn-sm", disabled: index === 0, "aria-label": `Move ${name} up`, onclick: () => move(-1) }, "↑"),
      el("button", { type: "button", class: "btn btn-sm", disabled: index === order.length - 1, "aria-label": `Move ${name} down`, onclick: () => move(1) }, "↓"));
  }));
  render();
  return { key: "candidates", node: field("Candidates (in priority order)", list), read: () => order.filter((name) => selected.has(name)) };
}

export async function renderCombos(main, context) {
  let state;
  try { state = await api.poolState(); } catch (error) { state = { error: error.message }; }
  if (!main.isConnected) return;
  const runtime = Object.entries(state.pools || {});
  const cooldowns = el("section", { class: "card card-body" }, el("h2", { class: "card-title" }, "Cooldown state"),
    state.error ? el("p", { class: "error" }, state.error) : runtime.length ?
      el("div", { class: "rows" }, runtime.map(([name, value]) => el("div", { class: "row" },
        el("a", { href: `#/aliases/${encodeURIComponent(name.split("/").at(-1))}` }, name),
        el("span", { class: "row-sub" }, value.cooldown_until ? `Cooldown until ${timeLabel(value.cooldown_until)}` : "Ready", value.last_error ? ` · ${value.last_error}` : "")))) :
      el("p", { class: "muted" }, "No cooldowns recorded."));
  resourcePage(main, context, { key: "pools", page: "combos", title: "Combos", put: api.putPool, remove: api.deletePool,
    fields: (value, config) => [candidatesField(value.candidates, Object.keys(config.aliases || {})), textField("description", value.description, { nullable: true })],
    extra: cooldowns,
  });
}
