import { el } from "../../core/dom.js";
import { dividerModel } from "./handoff-divider-model.js";

export function handoffDivider(record, loadTail) {
  const { label, file, tail } = dividerModel(record);
  const text = el("pre", { class: "chat-handoff-tail" }, tail ?? "");
  const details = el("details", { class: "chat-handoff-divider" },
    el("summary", {}, label), ...(file ? [el("code", {}, file)] : []), text);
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
