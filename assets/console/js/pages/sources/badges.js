// Skills / MCPs ページ向けのソース連携部品:
// 取り込み元インデックスの読み込み、行バッジ、詳細の Installed from (読み取り専用・宣言フォーム)、
// および MCPs ページの MCP 下書き行 (detail.js の draftCard を再利用)。

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { field, formSection, selectInput, textInput } from "../../components/form.js";
import { listRow, pathText } from "../../components/list.js";
import { closePeek, openPeek } from "../../components/peek.js";
import { errorLine } from "../../components/states.js";
import { secretChoices } from "./add-flow-fields.js";
import { draftCard } from "./detail.js";
import {
  applyDraftDiscarded,
  applyDraftEnabled,
  buildDeclaredOrigin,
  collectMcpDrafts,
  DECLARED_ORIGIN_KINDS,
  declaredOriginFields,
  itemIndex,
  sourceById,
  sourceChipInfo,
  sourceLabel,
} from "./model.js";

// ItemView を破壊せずに対応する SourceView を引けるようにする関連付け表。
const sourceByView = new WeakMap();

const sourceHref = (id) => (id ? `#/sources/${encodeSegment(id)}` : "#/sources");

function normalizeSecretNames(secrets) {
  if (Array.isArray(secrets)) return secrets;
  if (Array.isArray(secrets?.names)) return secrets.names;
  return [];
}

function registerSourceViews(payload) {
  const sources = Array.isArray(payload?.sources) ? payload.sources : [];
  const items = payload?.items;
  if (!items || typeof items !== "object") return;
  for (const kind of ["skills", "mcps"]) {
    const bucket = items[kind];
    if (!bucket || typeof bucket !== "object") continue;
    for (const view of Object.values(bucket)) {
      if (!view || typeof view !== "object") continue;
      const source = sourceById(sources, view.source_id);
      if (source) sourceByView.set(view, source);
    }
  }
}

/**
 * `GET /admin/sources` を取得し、lookup・sources・sourceFor・drafts を返す。
 * エンドポイント不在や取得失敗時は null を返し、呼び出し元のページをそのまま描画させる。
 */
export async function loadSourcesData() {
  try {
    const payload = await api.sources();
    if (!payload || typeof payload !== "object") return null;
    registerSourceViews(payload);
    const sources = Array.isArray(payload.sources) ? payload.sources : [];
    const lookup = itemIndex(payload);
    return {
      lookup,
      sources,
      sourceFor: (view) => sourceById(sources, view?.source_id),
      drafts: collectMcpDrafts(sources),
    };
  } catch {
    return null;
  }
}

/** `GET /admin/sources` から `(kind, name) => ItemView | null` を返す。失敗時は null。 */
export async function loadSourceIndex() {
  const data = await loadSourcesData();
  return data ? data.lookup : null;
}

/** Skills / MCPs 一覧の行メタ用チップ (種別 + 版、更新ありなら警告チップを併記)。 */
export function sourceChip(view) {
  const info = sourceChipInfo(view);
  if (!info) return null;
  const chip = el("span", { class: "chip source-chip", title: info.title }, info.text);
  if (!info.updateAvailable) return chip;
  return el("span", { class: "source-chip-group" },
    chip,
    statusChip({ tone: "warning", label: "Update available" }));
}

function readOnlyInstalledFrom(view, source, hintText) {
  const label = view?.label || sourceLabel(source);
  const version = view?.version || source?.version || null;
  const sourceId = view?.source_id || source?.id || null;
  const updateAvailable = view?.update === "available" || source?.check?.state === "available";
  return formSection({
    title: "Installed from",
    actions: el("a", { class: "btn btn-sm", href: sourceHref(sourceId) }, "View in Sources"),
    fields: [
      el("div", { class: "source-installed-summary" },
        el("span", { class: "mono small source-installed-label" }, label),
        version ? el("span", { class: "chip" }, version) : null,
        updateAvailable ? statusChip({ tone: "warning", label: "Update available" }) : null),
      el("p", { class: "hint" }, hintText),
    ],
  });
}

/** スキル詳細向けの読み取り専用 "Installed from" セクション。取り込み元が無ければ null。 */
export function skillInstalledFromSection(view, source = null) {
  if (!view && !source) return null;
  const resolved = source || (view ? sourceByView.get(view) : null);
  return readOnlyInstalledFrom(
    view,
    resolved,
    "Imported from a source. Check for updates, update, or forget it on the Sources page.",
  );
}

function stopDirtyPropagation(node) {
  for (const type of ["input", "change"]) {
    node.addEventListener(type, (event) => { event.stopPropagation?.(); });
  }
}

function declaredOriginSection({ name, view, source, secrets, onSaved }) {
  const initialOrigin = source?.origin || view?.origin || null;
  const initial = declaredOriginFields(initialOrigin);
  let hasOrigin = Boolean(source?.kind === "declared" || view?.kind === "declared" || initialOrigin);
  let sourceId = source?.id || view?.source_id || null;
  let updateAvailable = view?.update === "available" || source?.check?.state === "available";

  const secretNames = normalizeSecretNames(secrets);
  const kindSelect = selectInput(initial.kind, DECLARED_ORIGIN_KINDS, { "aria-label": "Kind" });
  const packageInput = textInput(initial.package, { "aria-label": "Package", placeholder: "@scope/name or name" });
  const repoInput = textInput(initial.repo, { "aria-label": "Repository", placeholder: "owner/repo or https://github.com/owner/repo" });
  const versionInput = textInput(initial.version, { "aria-label": "Version", placeholder: "1.2.3 or v1.2.0 (optional)" });
  const tokenSelect = selectInput(initial.token_secret, secretChoices(secretNames), { "aria-label": "Token secret" });

  const packageField = field("Package", packageInput);
  const repoField = field("Repository", repoInput);
  const versionField = field("Version", versionInput);
  const tokenField = field("Token secret", tokenSelect, {
    hint: el("span", { class: "hint" }, "Needed for private repositories."),
  });

  const status = errorLine();
  const done = el("span", { class: "hint", role: "status" });
  const saveBtn = el("button", { class: "btn btn-sm btn-primary", type: "button" }, "Save");
  const clearBtn = el("button", { class: "btn btn-sm", type: "button" }, "Clear");
  const sourceLinkSlot = el("span", { class: "source-origin-link-slot" });

  let busy = false;

  const syncKind = () => {
    const isGithub = kindSelect.value === "github";
    packageField.hidden = isGithub;
    repoField.hidden = !isGithub;
    tokenField.hidden = !isGithub;
  };

  const syncControls = () => {
    kindSelect.disabled = busy;
    packageInput.disabled = busy;
    repoInput.disabled = busy;
    versionInput.disabled = busy;
    tokenSelect.disabled = busy;
    saveBtn.disabled = busy;
    clearBtn.hidden = !hasOrigin;
    clearBtn.disabled = busy || !hasOrigin;
    sourceLinkSlot.replaceChildren(
      ...[
        hasOrigin && updateAvailable ? statusChip({ tone: "warning", label: "Update available" }) : null,
        hasOrigin && sourceId ? el("a", { class: "btn btn-sm", href: sourceHref(sourceId) }, "View in Sources") : null,
      ].filter(Boolean),
    );
  };

  const clearFeedback = () => {
    status.textContent = "";
    done.textContent = "";
  };

  kindSelect.addEventListener("change", () => {
    clearFeedback();
    syncKind();
  });
  for (const control of [packageInput, repoInput, versionInput]) {
    control.addEventListener("input", clearFeedback);
    control.addEventListener("keydown", (event) => {
      // 外側の MCP 編集フォームが送信されるのを防ぎ、Installed from の保存だけを実行する。
      if (event.key !== "Enter") return;
      event.preventDefault();
      saveOrigin();
    });
  }
  tokenSelect.addEventListener("change", clearFeedback);

  const saveOrigin = async () => {
    if (busy) return;
    clearFeedback();
    const origin = buildDeclaredOrigin(kindSelect.value, {
      package: packageInput.value,
      repo: repoInput.value,
      version: versionInput.value,
      token_secret: tokenSelect.value,
    });
    if (origin.error) {
      status.textContent = origin.error;
      return;
    }
    busy = true;
    syncControls();
    try {
      const result = await api.putMcpOrigin(name, origin);
      hasOrigin = true;
      sourceId = result?.source?.id || sourceId;
      updateAvailable = result?.source?.check?.state === "available";
      done.textContent = "Saved.";
      busy = false;
      syncControls();
      await onSaved?.(result?.source || null);
    } catch (error) {
      status.textContent = error.message;
      busy = false;
      syncControls();
    }
  };

  saveBtn.addEventListener("click", saveOrigin);
  clearBtn.addEventListener("click", async () => {
    if (busy || !hasOrigin) return;
    clearFeedback();
    busy = true;
    syncControls();
    try {
      await api.deleteMcpOrigin(name);
      hasOrigin = false;
      sourceId = null;
      updateAvailable = false;
      kindSelect.value = "npm";
      packageInput.value = "";
      repoInput.value = "";
      versionInput.value = "";
      tokenSelect.value = "";
      syncKind();
      done.textContent = "Cleared.";
      busy = false;
      syncControls();
      await onSaved?.(null);
    } catch (error) {
      status.textContent = error.message;
      busy = false;
      syncControls();
    }
  });

  syncKind();
  syncControls();

  const body = el("div", { class: "source-origin-form" },
    el("p", { class: "hint" }, "Record the npm package or GitHub repository this server came from so Sources can check for updates."),
    el("div", { class: "form-grid" },
      field("Kind", kindSelect),
      packageField,
      repoField,
      versionField,
      tokenField),
    el("div", { class: "inline-actions" }, saveBtn, clearBtn, done),
    status);
  // Installed from の編集は MCP 定義自体の未保存状態 (entityForm) を汚さない。
  stopDirtyPropagation(body);

  return formSection({
    title: "Installed from",
    actions: sourceLinkSlot,
    fields: body,
  });
}

/**
 * MCP 詳細向けの "Installed from" セクション。
 * 取り込み済みなら読み取り専用＋Sources へのリンク、それ以外は npm / GitHub の宣言フォームを返す。
 */
export function installedFromSection({ name, view = null, source = null, secrets = null, onSaved = null }) {
  const resolved = source || (view && typeof view === "object" ? sourceByView.get(view) || null : null);
  const isImported = resolved?.kind === "imported" || (!resolved && Boolean(view) && view.kind !== "declared");
  if (isImported) {
    return readOnlyInstalledFrom(
      view,
      resolved,
      "Imported from a source. Check for updates or forget it on the Sources page.",
    );
  }
  return declaredOriginSection({ name, view, source: resolved, secrets, onSaved });
}

/**
 * MCPs ページに表示する "Draft MCP servers" スロットを生成する (A1)。
 * 下書きは config.mcps に入れずソースレコードのまま表示し、"Enable…" で detail.js の draftCard を開く。
 */
export function createMcpDraftsSlot({ initialSources = [], refresh = async () => {}, main = null }) {
  let sources = Array.isArray(initialSources) ? initialSources : [];
  const slot = el("div", { class: "mcp-drafts-slot" });

  const openDraftPeek = (entry) => {
    const { source, draft } = entry;
    const body = el("div", { class: "source-detail" },
      el("p", { class: "hint" },
        "Added as a draft from ",
        el("a", { class: "mono", href: sourceHref(source.id) }, entry.sourceLabel),
        ". Nothing runs until you enable it."),
      draftCard(source, draft, {
        onDraftEnabled: async (draftName, enabledName) => {
          const message = `Enabled MCP server "${enabledName}".`;
          sources = applyDraftEnabled(sources, source.id, draftName, enabledName);
          closePeek({ force: true, skipOnClose: true });
          await refresh({ notice: message });
          if (!main || main.isConnected) draw();
        },
        onDraftDiscarded: async (draftName) => {
          sources = applyDraftDiscarded(sources, source.id, draftName);
          closePeek({ force: true, skipOnClose: true });
          await refresh();
          if (!main || main.isConnected) draw();
        },
      }));
    openPeek({
      title: draft.name,
      titleMono: true,
      subtitle: entry.sourceLabel,
      badge: statusChip({ tone: "warning", label: "Draft" }),
      body,
      onClose: () => {
        if (location.hash && location.hash !== "#/mcps") location.hash = "#/mcps";
      },
    });
  };

  const draw = () => {
    const drafts = collectMcpDrafts(sources);
    if (!drafts.length) {
      slot.replaceChildren();
      return;
    }
    slot.replaceChildren(card({
      title: "Draft MCP servers",
      count: drafts.length,
      ariaLabel: "Draft MCP servers list",
      className: "mcp-drafts-card",
      flush: true,
      body: el("div", { class: "rows" }, drafts.map((entry) => {
        const enableBtn = el("button", { class: "btn btn-sm btn-primary", type: "button" }, "Enable…");
        enableBtn.addEventListener("click", () => openDraftPeek(entry));
        return listRow({
          title: entry.draft.name,
          titleMono: true,
          sub: el("span", { class: "mcp-sub" },
            entry.summary ? pathText(entry.summary) : null,
            el("span", { class: "small muted" }, `From ${entry.sourceLabel}`)),
          meta: [
            el("span", { class: "chip" }, entry.transport),
            statusChip({ tone: "warning", label: "Draft" }),
            enableBtn,
          ],
        });
      })),
    }));
  };

  draw();
  return slot;
}
