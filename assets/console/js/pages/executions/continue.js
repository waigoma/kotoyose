// Executions: "Continue with another model" form, which forks the conversation after a handoff preview.

import { api } from "../../core/api.js";
import { card } from "../../components/card.js";
import { errorLine } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { conversationHref } from "./routes.js";

function modelChoices(config) {
  return [...new Set([
    ...Object.keys((config && config.aliases) || {}),
    ...Object.keys((config && config.pools) || {}),
  ])].sort();
}

/** `null` when the config has no alias or pool to continue on. */
export function continuePanel(source, config, isAlive) {
  const models = modelChoices(config);
  if (!models.length) return null;
  const model = el("select", { name: "model", class: "input" },
    models.map((name) => el("option", { value: name }, name)));
  model.value = models[0];
  const message = el("textarea", {
    name: "message", class: "input", required: true,
    placeholder: "Continue this conversation on the selected model…",
  });
  const status = el("div", { class: "small muted", "aria-live": "polite" });
  const result = el("div", { "aria-live": "polite" });
  const submit = el("button", { type: "submit", class: "btn" }, "Continue (Fork)");
  let running = false;
  let previewing = false;
  let blocked = false;
  let revision = 0;
  const sync = () => { submit.disabled = running || previewing || blocked; };

  async function preview() {
    const current = ++revision;
    blocked = false;
    status.replaceChildren();
    previewing = typeof api.handoffPreview === "function";
    sync();
    if (!previewing) return;
    status.textContent = "Checking handoff…";
    try {
      const data = await api.handoffPreview({ ...source, model: model.value });
      if (current !== revision || !isAlive()) return;
      blocked = data.policy_blocked_reason != null;
      status.replaceChildren(blocked ? errorLine(data.policy_blocked_reason)
        : el("span", {}, `${data.handoff_turns_included} / ${data.handoff_turns_total} turns · ${data.preview_bytes} bytes${data.handoff_truncated ? " · truncated" : ""}`));
    } catch {
      if (current === revision && isAlive()) status.replaceChildren();
    } finally {
      if (current === revision && isAlive()) { previewing = false; sync(); }
    }
  }
  model.addEventListener("change", preview);

  const form = el("form", { class: "stack" },
    el("label", {}, "Model", model), el("label", {}, "Message", message), status, submit, result);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (running || previewing || blocked || !message.value.trim() || !isAlive()) return;
    running = true;
    model.disabled = true;
    sync();
    result.replaceChildren();
    try {
      const data = await api.continueSession({ ...source, model: model.value, message: message.value });
      if (!isAlive()) return;
      result.replaceChildren(el("pre", { class: "turn-text" }, data.response),
        el("a", { href: conversationHref(data.conversation_key) },
          `Open forked session (${data.conversation_key})`));
    } catch (err) {
      if (isAlive()) result.replaceChildren(errorLine(err.message));
    } finally {
      running = false;
      if (isAlive()) { model.disabled = false; sync(); }
    }
  });
  void preview();
  return card({ title: "Continue with another model", body: form, ariaLabel: "Continue with another model" });
}
