// 取り込み元の詳細ビュー (side peek 内): メタデータ・チェック・更新・連携解除・アイテム一覧・MCP 下書き操作。

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { timeLabel } from "../../core/format.js";
import { statusChip } from "../../components/badge.js";
import { confirmButton } from "../../components/confirm.js";
import { field, formSection, textInput, validateName } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { errorLine, notice } from "../../components/states.js";
import { itemRoute, mcpServerSummary, sourceLabel, updateBadge } from "./model.js";

const FORGET_HINT = "Keeps the skills and MCP servers; only the link to the source is removed.";
const DRAFTS_DESC = "Added as drafts. Nothing runs until you enable one.";
const ITEM_KIND_LABELS = {
  skill: "Skill",
  mcp: "MCP",
};

/** `CheckView` (または null) から状態チップを描画する。`title` がある場合はホバー表示も付ける。 */
export function updateStatusChip(check) {
  const badge = updateBadge(check);
  const chip = statusChip({ tone: badge.tone, label: badge.label });
  if (badge.title) chip.setAttribute("title", badge.title);
  return chip;
}

function itemHref(item) {
  if (item?.present === false) return null;
  const route = itemRoute(item?.kind);
  return route && item?.name ? `#/${route}/${encodeSegment(item.name)}` : null;
}

function metadataBlock(source) {
  const checkedAt = source.check?.checked_at
    ? el("span", { class: "small muted", title: source.check.checked_at }, timeLabel(source.check.checked_at))
    : null;
  return el("dl", { class: "kv" },
    el("dt", {}, "Origin"),
    el("dd", { class: "mono" }, sourceLabel(source)),
    el("dt", {}, "Version"),
    el("dd", {}, source.version ? el("span", { class: "chip" }, source.version) : "—"),
    el("dt", {}, "Installed"),
    el("dd", {}, source.installed_at ? timeLabel(source.installed_at) : "—"),
    el("dt", {}, "Last check"),
    el("dd", {}, el("span", { class: "source-check-value" }, updateStatusChip(source.check), checkedAt)),
  );
}

function actionsBlock(source, { onChecked, onUpdate, onForgotten }) {
  const status = errorLine();
  const checkBtn = el("button", { class: "btn", type: "button", "data-source-action": "check" }, "Check now");
  // Declared origins cannot be re-imported, and an up-to-date source has nothing to update.
  const updateBtn = source.kind === "declared" || source.check?.state === "up_to_date"
    ? null
    : el("button", { class: "btn btn-primary", type: "button" }, "Update…");
  let forgetBtn = null;

  const setBusy = (busy) => {
    checkBtn.disabled = busy;
    if (updateBtn) updateBtn.disabled = busy;
    if (forgetBtn) forgetBtn.disabled = busy;
  };

  checkBtn.addEventListener("click", async () => {
    if (checkBtn.disabled) return;
    status.textContent = "";
    checkBtn.textContent = "Checking…";
    setBusy(true);
    try {
      const result = await api.checkSource(source.id);
      await onChecked?.(result?.check ?? null);
    } catch (error) {
      status.textContent = error?.message || String(error);
      checkBtn.textContent = "Check now";
      setBusy(false);
    }
  });

  if (updateBtn) {
    updateBtn.addEventListener("click", async () => {
      status.textContent = "";
      try {
        await onUpdate?.(source);
      } catch (error) {
        status.textContent = error?.message || String(error);
      }
    });
  }

  forgetBtn = confirmButton({
    label: "Forget source",
    confirmLabel: "Confirm forget",
    status,
    setBusy,
    onConfirm: async () => {
      await api.forgetSource(source.id);
      await onForgotten?.(source.id);
    },
    after: "#/sources",
  });

  return el("div", { class: "source-detail-actions" },
    el("div", { class: "inline-actions" }, checkBtn, updateBtn, forgetBtn),
    el("p", { class: "hint" }, FORGET_HINT),
    status);
}

function itemsSection(source) {
  const items = source.items || [];
  const content = items.length === 0
    ? el("p", { class: "hint" }, "No items tracked by this source.")
    : el("div", { class: "source-items-box" },
      el("div", { class: "rows" }, items.map((item) => {
        const removed = item.present === false;
        const kindLabel = Object.hasOwn(ITEM_KIND_LABELS, item.kind) ? ITEM_KIND_LABELS[item.kind] : item.kind;
        const row = listRow({
          title: item.name,
          titleMono: true,
          href: itemHref(item),
          meta: [
            item.modified ? statusChip({ tone: "warning", label: "edited locally" }) : null,
            removed ? el("span", { class: "chip source-item-removed" }, "removed") : null,
            kindLabel ? el("span", { class: "chip" }, kindLabel) : null,
          ],
        });
        if (removed) row.classList.add("source-item-muted");
        return row;
      })));
  return formSection({ title: "Items", fields: content });
}

/** 1 件の MCP 下書きカード (Sources 詳細・MCPs ページの有効化フロー共用)。 */
export function draftCard(source, draft, { onDraftEnabled, onDraftDiscarded }) {
  const status = errorLine();
  const summary = mcpServerSummary(draft.server);
  const warnings = Array.isArray(draft.warnings) ? draft.warnings : [];
  const nameInput = textInput(draft.name, {
    "aria-label": `Enable ${draft.name} as`,
    "data-source-draft-input": draft.name,
  });
  const enableBtn = el("button", { class: "btn btn-primary btn-sm", type: "button" }, "Enable");
  let discardBtn = null;

  const setBusy = (busy) => {
    enableBtn.disabled = busy;
    nameInput.disabled = busy;
    if (discardBtn) discardBtn.disabled = busy;
  };

  enableBtn.addEventListener("click", async () => {
    if (enableBtn.disabled) return;
    status.textContent = "";
    const check = validateName(nameInput.value, true);
    if (check.error) {
      status.textContent = check.error;
      return;
    }
    setBusy(true);
    try {
      const result = await api.enableMcpDraft(source.id, draft.name, check.name);
      await onDraftEnabled?.(draft.name, result?.name || check.name);
    } catch (error) {
      status.textContent = error?.message || String(error);
      setBusy(false);
    }
  });

  discardBtn = confirmButton({
    label: "Discard",
    confirmLabel: "Confirm discard",
    className: "btn btn-sm btn-quiet-danger",
    status,
    setBusy,
    onConfirm: async () => {
      await api.discardMcpDraft(source.id, draft.name);
      await onDraftDiscarded?.(draft.name);
    },
  });

  return el("div", { class: "source-draft" },
    el("div", { class: "source-draft-head" },
      el("span", { class: "item-name mono" }, draft.name),
      draft.server?.type ? el("span", { class: "chip" }, draft.server.type) : null),
    summary ? el("p", { class: "source-draft-summary mono small" }, summary) : null,
    warnings.length
      ? el("ul", { class: "source-draft-warnings small" }, warnings.map((text) => el("li", {}, text)))
      : null,
    el("div", { class: "source-draft-controls" },
      field("Enable as", nameInput),
      el("div", { class: "source-draft-buttons" }, enableBtn, discardBtn)),
    status);
}

function draftsSection(source, callbacks) {
  const drafts = source.drafts || [];
  if (!drafts.length) return null;
  return formSection({
    title: "Draft MCP servers",
    description: DRAFTS_DESC,
    fields: el("div", { class: "source-drafts" }, drafts.map((draft) => draftCard(source, draft, callbacks))),
  });
}

/** 取り込み元詳細の side peek ボディを組み立てる。 */
export function sourceDetailBody(source, callbacks = {}) {
  const { noticeText = null } = callbacks;
  return el("div", { class: "source-detail" },
    noticeText ? notice(noticeText, { tone: "info" }) : null,
    metadataBlock(source),
    actionsBlock(source, callbacks),
    itemsSection(source),
    draftsSection(source, callbacks));
}
