// プレビュー結果の描画専用モジュール (API 呼び出しなし)。
// スキル選択テーブル・MCP 下書き・対象外/スキップ一覧・ローカル編集の選択・実行ボタンを描画する。

import { encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { checkbox, checkRow, formSection, textInput } from "../../components/form.js";
import { errorLine, notice } from "../../components/states.js";
import { mcpServerSummary } from "./model.js";
import {
  FLOW_MODES,
  LOCAL_CHANGE_CHOICES,
  MODE_COPY,
  canSubmit,
  layoutLabel,
  modifiedSkillNames,
  skillConflictReasons,
} from "./add-flow-state.js";

const DRAFTS_COPY = "Added as drafts. Nothing runs until you enable one.";

function noteListSection(title, items) {
  if (!items || items.length === 0) return null;
  return formSection({
    title,
    fields: el("ul", { class: "source-note-list small" }, items.map((item) => el("li", {},
      item.path ? el("span", { class: "mono" }, item.path) : null,
      item.path && item.reason ? " — " : null,
      item.reason || ""))),
  });
}

/**
 * "Select all / Clear all" for a list of include checkboxes. `toggle(key, include)` updates the flow state;
 * buttons hide when every box already has that value. Returns the toolbar node and a `sync()` to refresh it.
 */
function bulkToggle(boxes, toggle, registerDisable, label) {
  const setAll = (include) => {
    for (const [key, box] of boxes) {
      if (box.disabled || box.checked === include) continue;
      box.checked = include;
      toggle(key, include);
    }
  };
  const selectAll = el("button", { type: "button", class: "btn btn-sm", "aria-label": `Select all ${label}`, onclick: () => setAll(true) }, "Select all");
  const clearAll = el("button", { type: "button", class: "btn btn-sm", "aria-label": `Clear all ${label}`, onclick: () => setAll(false) }, "Clear all");
  const count = el("span", { class: "small muted" });
  registerDisable(selectAll);
  registerDisable(clearAll);
  const node = el("div", { class: "source-bulk-toggle" }, count, selectAll, clearAll);
  const sync = (submitting = false) => {
    const values = [...boxes.values()].map((box) => box.checked);
    const on = values.filter(Boolean).length;
    count.textContent = `${on} / ${values.length} selected`;
    selectAll.disabled = submitting || on === values.length;
    clearAll.disabled = submitting || on === 0;
  };
  node.hidden = boxes.size < 2;
  return { node, sync };
}

function draftsPreviewSection(drafts, selection, onDraftToggle, registerDisable) {
  if (!drafts.length) return null;
  const boxes = new Map();
  const rows = drafts.map((draft) => {
    const current = selection.drafts.find((item) => item.name === draft.name);
    const includeBox = checkbox(current.include, { "aria-label": `Include MCP draft ${draft.name}` });
    includeBox.addEventListener("change", () => onDraftToggle(draft.name, includeBox.checked));
    registerDisable(includeBox);
    boxes.set(draft.name, includeBox);
    const summary = mcpServerSummary(draft.server);
    const warnings = Array.isArray(draft.warnings) ? draft.warnings : [];
    return el("div", { class: "source-draft" },
      el("div", { class: "source-draft-head" },
        checkRow(includeBox, el("span", { class: "item-name mono" }, draft.name)),
        draft.server?.type ? el("span", { class: "chip" }, draft.server.type) : null),
      summary ? el("p", { class: "source-draft-summary mono small" }, summary) : null,
      warnings.length
        ? el("ul", { class: "source-draft-warnings small" }, warnings.map((text) => el("li", {}, text)))
        : null);
  });
  const bulk = bulkToggle(boxes, onDraftToggle, registerDisable, "MCP drafts");
  const section = formSection({
    title: "MCP drafts",
    description: DRAFTS_COPY,
    fields: [bulk.node, el("div", { class: "source-drafts" }, rows)],
  });
  return { section, sync: bulk.sync };
}

function localChangesSection(state, onLocalChange, registerDisable) {
  if (state.mode !== FLOW_MODES.UPDATE || modifiedSkillNames(state.preview).length === 0) return null;
  const description = el("span", {});
  const section = formSection({
    title: "Edited locally",
    description,
    fields: el("div", { class: "source-local-choices", role: "radiogroup", "aria-label": "Edited locally" },
      LOCAL_CHANGE_CHOICES.map((choice) => {
        const radio = el("input", {
          type: "radio",
          name: "source-local-changes",
          value: choice.value,
          checked: state.localChanges === choice.value,
        });
        radio.addEventListener("change", () => {
          if (radio.checked) onLocalChange(choice.value);
        });
        registerDisable(radio);
        return checkRow(radio, choice.label);
      })),
  });
  return { section, description };
}

/**
 * プレビュー結果 DOM と、入力変更時にフォーカスを保ったまま差分同期する `sync(state)` を返す。
 */
export function renderPreviewView(initialState, { onSkillToggle, onSkillRename, onDraftToggle, onLocalChange, onSubmit }) {
  const preview = initialState.preview;
  const copy = MODE_COPY[initialState.mode];
  const rowRefs = new Map();
  const busyControls = [];
  const registerDisable = (control) => { busyControls.push(control); };
  const conflictSummary = el("p", { class: "hint source-conflict-summary" });
  const submitErrorEl = errorLine(initialState.submitError);
  const submitBtn = el("button", { class: "btn btn-primary", type: "button", onclick: onSubmit }, copy.submitLabel);

  const skills = preview.skills || [];
  const skillBoxes = new Map();
  const skillRows = skills.map((orig) => {
    const current = initialState.selection.skills.find((item) => item.source_path === orig.source_path);
    const includeBox = checkbox(current.include, { "aria-label": `Include skill ${orig.source_path || orig.name}` });
    const nameInput = textInput(current.name, { "aria-label": `Skill name for ${orig.source_path || orig.name}` });
    const conflictSlot = el("span", { class: "source-skill-conflict" });

    includeBox.addEventListener("change", () => onSkillToggle(orig.source_path, includeBox.checked));
    nameInput.addEventListener("input", () => onSkillRename(orig.source_path, nameInput.value));
    registerDisable(includeBox);
    skillBoxes.set(orig.source_path, includeBox);
    rowRefs.set(orig.source_path, { nameInput, conflictSlot });

    return el("tr", {},
      el("td", { class: "source-col-check" }, includeBox),
      el("td", { class: "source-col-name" }, nameInput, conflictSlot),
      el("td", { class: "source-col-info" },
        el("div", { class: "source-skill-meta" },
          orig.source_path ? el("span", { class: "mono small muted" }, orig.source_path) : null,
          typeof orig.files === "number"
            ? el("span", { class: "small muted" }, `${orig.files} ${orig.files === 1 ? "file" : "files"}`)
            : null,
          orig.modified ? statusChip({ tone: "warning", label: "edited locally" }) : null),
        orig.description ? el("div", { class: "small muted" }, orig.description) : null));
  });

  const skillsContent = skills.length === 0
    ? el("p", { class: "hint" }, "No skills found in this source.")
    : el("div", { class: "source-preview-table-wrap" },
      el("table", { class: "table source-preview-table" },
        el("thead", {}, el("tr", {}, el("th", {}, "Use"), el("th", {}, "Skill name"), el("th", {}, "Details"))),
        el("tbody", {}, skillRows)));

  const existingNotice = initialState.mode === FLOW_MODES.ADD && preview.existing_source_id
    ? notice("This source is already imported.", {
      tone: "warning",
      action: el("a", {
        class: "btn btn-sm",
        href: `#/sources/${encodeSegment(preview.existing_source_id)}/update`,
      }, "Update existing"),
    })
    : null;

  const skillBulk = bulkToggle(skillBoxes, onSkillToggle, registerDisable, "skills");
  const draftsRef = draftsPreviewSection(preview.mcp_drafts || [], initialState.selection, onDraftToggle, registerDisable);
  const localChangesRef = localChangesSection(initialState, onLocalChange, registerDisable);

  const nodes = [
    formSection({
      title: "Preview",
      fields: [
        existingNotice,
        el("dl", { class: "kv" },
          el("dt", {}, "Version"),
          el("dd", {}, preview.version ? el("span", { class: "chip" }, preview.version) : "—"),
          el("dt", {}, "Layout"),
          el("dd", {}, preview.layout ? el("span", { class: "chip" }, layoutLabel(preview.layout)) : "—")),
      ],
    }),
    formSection({ title: "Skills", fields: [skillBulk.node, skillsContent, conflictSummary] }),
    draftsRef?.section || null,
    noteListSection("Not imported", preview.ignored),
    noteListSection("Skipped", preview.skipped),
    localChangesRef?.section || null,
    el("div", { class: "source-flow-actions" }, submitErrorEl, submitBtn),
  ].filter(Boolean);

  const sync = (state) => {
    const reasons = skillConflictReasons(state.selection, preview);
    for (const control of busyControls) control.disabled = state.submitting;
    skillBulk.sync(state.submitting);
    draftsRef?.sync(state.submitting);
    for (const skill of state.selection.skills) {
      const ref = rowRefs.get(skill.source_path);
      if (!ref) continue;
      ref.nameInput.disabled = !skill.include || state.submitting;
      const reason = reasons.get(skill.source_path);
      ref.conflictSlot.replaceChildren(...(reason ? [statusChip({ tone: "negative", label: reason })] : []));
    }
    if (localChangesRef) {
      const includedModified = modifiedSkillNames(preview, state.selection);
      localChangesRef.section.hidden = includedModified.length === 0;
      localChangesRef.description.textContent = includedModified.length > 0
        ? `Modified skills: ${includedModified.join(", ")}. Choose how to handle local edits.`
        : "";
    }
    conflictSummary.textContent = reasons.size > 0
      ? "Resolve skill name conflicts (rename or uncheck) before continuing."
      : "";
    submitErrorEl.textContent = state.submitError || "";
    submitBtn.disabled = !canSubmit(state);
    submitBtn.textContent = state.submitting ? copy.submittingLabel : copy.submitLabel;
  };

  sync(initialState);
  return { nodes, sync };
}
