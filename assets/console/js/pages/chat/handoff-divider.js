import { el } from "../../core/dom.js";
import { dividerModel } from "./handoff-divider-model.js";

function buildSummary({ from, to, countText, label, rewind }) {
  if (rewind) return el("summary", { class: "chat-handoff-summary" }, label);
  return el("summary", { class: "chat-handoff-summary" },
    el("span", { class: "chat-handoff-label" },
      el("span", { class: "chat-handoff-models" },
        el("span", { class: "chat-handoff-from" }, from),
        el("span", { class: "chat-handoff-arrow" }, " → "),
        el("span", { class: "chat-handoff-to" }, to)),
      el("span", { class: "chat-handoff-count" }, ` · ${countText}`)));
}

export function handoffDivider(record, loadTail) {
  const model = dividerModel(record);
  const { file, tail } = model;
  if (model.rewind && record.mode !== "handoff") {
    return el("div", { class: "chat-handoff-divider" }, model.label);
  }
  const text = el("pre", { class: "chat-handoff-tail" }, tail ?? "");
  const body = el("div", { class: "chat-handoff-body" },
    ...(file ? [el("div", { class: "chat-handoff-file mono" }, el("code", {}, file))] : []),
    text);
  const details = el("details", { class: "chat-handoff-divider" }, buildSummary(model), body);
  let loaded = tail !== null;
  details.addEventListener("toggle", async () => {
    if (!details.open || loaded) return;
    loaded = true;
    text.textContent = "Loading handoff…";
    try {
      text.textContent = await loadTail();
    } catch {
      loaded = false;
      text.textContent = "Could not load handoff.";
    }
  });
  return details;
}
