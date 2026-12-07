import { el } from "../../core/dom.js";
import { dividerModel } from "./handoff-divider-model.js";

function buildRewindLabel({ preview, countText, truncated }) {
  return el("span", { class: "chat-handoff-label chat-rewind-label" },
    el("span", { class: "chat-rewind-glyph", "aria-hidden": "true" }, "↺"),
    " Rewound from ",
    el("span", { class: "chat-rewind-preview" }, `"${preview}"`),
    el("span", { class: "chat-handoff-count" }, ` · ${countText}`),
    truncated ? el("span", { class: "chat-rewind-truncated" }, " · history truncated") : null);
}

function buildSummary(model) {
  const { from, to, countText, rewind } = model;
  if (rewind) {
    return el("summary", { class: "chat-handoff-summary" }, buildRewindLabel(model));
  }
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
    return el("div", { class: "chat-handoff-divider chat-handoff-divider--rewind" },
      el("div", { class: "chat-handoff-summary chat-handoff-summary--static" },
        buildRewindLabel(model)));
  }
  const text = el("pre", { class: "chat-handoff-tail" }, tail ?? "");
  const body = el("div", { class: "chat-handoff-body" },
    ...(file ? [el("div", { class: "chat-handoff-file mono" }, el("code", {}, file))] : []),
    text);
  const details = el("details", {
    class: model.rewind ? "chat-handoff-divider chat-handoff-divider--rewind" : "chat-handoff-divider",
  }, buildSummary(model), body);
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
