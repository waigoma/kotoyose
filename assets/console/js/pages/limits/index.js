// Limits: the size limits for skills (one file, and one skill in total). They apply to Sources imports,
// the Library, and the files handed to the agent, and take effect on the next operation without a restart.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { field, textInput } from "../../components/form.js";
import { pageHeader } from "../../components/page.js";
import { errorLine, errorState, loadingState } from "../../components/states.js";
import { mibLabel, mibText, parseLimits } from "./model.js";

function limitsForm(limits, onSaved) {
  const { defaults, bounds } = limits;
  const fileInput = textInput(mibText(limits.file_bytes), {
    "aria-label": "Skill file size (MiB)", inputmode: "decimal", autocomplete: "off",
  });
  const skillInput = textInput(mibText(limits.skill_bytes), {
    "aria-label": "Skill total size (MiB)", inputmode: "decimal", autocomplete: "off",
  });
  const status = errorLine("");
  const note = el("p", { class: "small muted", role: "status" });
  const save = el("button", { class: "btn btn-primary", type: "submit" }, "Save limits");
  const reset = el("button", { class: "btn", type: "button" }, "Use defaults");

  reset.addEventListener("click", () => {
    fileInput.value = mibText(defaults.file_bytes);
    skillInput.value = mibText(defaults.skill_bytes);
    status.textContent = "";
    note.textContent = "";
  });

  const submit = async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    status.textContent = "";
    note.textContent = "";
    const parsed = parseLimits(fileInput.value, skillInput.value, bounds);
    if (parsed.error) {
      status.textContent = parsed.error;
      return;
    }
    save.disabled = true;
    try {
      const saved = await api.saveSkillLimits(parsed);
      fileInput.value = mibText(saved.file_bytes);
      skillInput.value = mibText(saved.skill_bytes);
      note.textContent = "Saved. The new limits apply from the next import or turn.";
      onSaved?.(saved);
    } catch (error) {
      // The server's 422 message is shown as is.
      status.textContent = error.message;
    } finally {
      save.disabled = false;
    }
  };

  return el("form", { class: "card-body form", onsubmit: submit },
    el("div", { class: "form-grid" },
      field("Skill file size (MiB)", fileInput, {
        hint: el("span", { class: "hint" },
          `Largest single file in a skill. Default ${mibLabel(defaults.file_bytes)} · allowed ${mibLabel(bounds.file_bytes.min)} to ${mibLabel(bounds.file_bytes.max)}.`),
      }),
      field("Skill total size (MiB)", skillInput, {
        hint: el("span", { class: "hint" },
          `All files of one skill together; at least the file size. Default ${mibLabel(defaults.skill_bytes)} · up to ${mibLabel(bounds.skill_bytes.max)}.`),
      })),
    status,
    el("div", { class: "form-actions" },
      note,
      el("div", { class: "form-actions-end" }, reset, save)));
}

export async function renderLimits(main, { refresh }) {
  main.append(pageHeader({
    title: "Limits",
    subtitle: "Size limits for skills imported from Sources, stored in the Library, and handed to agents. Binary files such as images count too.",
  }));
  const body = el("div", {}, loadingState());
  main.append(el("div", { class: "page-stack" }, card({
    title: "Skill size", ariaLabel: "Skill size limits", flush: true, body,
  })));
  try {
    const limits = await api.skillLimits();
    if (!main.isConnected) return;
    body.replaceChildren(limitsForm(limits));
  } catch (error) {
    if (!main.isConnected) return;
    const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => refresh() }, "Retry");
    body.replaceChildren(el("div", { class: "card-body" }, errorState(`Could not load the limits: ${error.message}`, retry)));
  }
}
