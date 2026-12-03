// 追加 (`#/sources/new`)・更新 (`#/sources/<id>/update`) ウィザードのコントローラと API 連携。
// 状態遷移・トークン管理は `add-flow-state.js`、入力部品は `add-flow-fields.js`、プレビュー描画は `preview-view.js` が担う。

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { fieldGroup, segmentedControl } from "../../components/form.js";
import { errorLine, errorState, loadingState } from "../../components/states.js";
import { sourceLabel } from "./model.js";
import {
  githubFieldsGrid,
  localFolderField,
  npmFieldsGrid,
  renderCatalogPlugins,
  secretChoices,
} from "./add-flow-fields.js";
import { renderPreviewView } from "./preview-view.js";
import {
  CATALOG_KINDS,
  FLOW_MODES,
  SOURCE_KINDS,
  applyCatalogFailed,
  applyCatalogLoaded,
  applyPreviewFailed,
  applyPreviewLoaded,
  applySubmitFailed,
  applySubmitSucceeded,
  buildCatalogLocation,
  buildFlowOrigin,
  buildSubmitRequest,
  canPreview,
  canSubmit,
  createAddState,
  createUpdateState,
  selectPlugin,
  setCatalogField,
  setCatalogKind,
  setDraftIncluded,
  setField,
  setKind,
  setLocalChanges,
  setSkillIncluded,
  setSkillName,
  startCatalogLoad,
  startPreview,
  startSubmit,
} from "./add-flow-state.js";

const SUBMIT_CALLERS = {
  [FLOW_MODES.ADD]: (_state, body) => api.installSource(body),
  [FLOW_MODES.UPDATE]: (state, body) => api.updateSource(state.sourceId, body),
};

function renderFlow(initialState, { onSaved }) {
  let state = initialState;
  let secretNames = [];
  let secretSelects = [];
  let mounted = true;

  const configSlot = el("div", { class: "source-flow-config" });
  const previewSlot = el("div", { class: "source-flow-preview" });
  const root = el("div", { class: "source-flow" }, configSlot, previewSlot);

  let previewBtn = null;
  let previewErrorEl = null;
  let catalogSlot = null;
  let loadPluginsBtn = null;
  let activePreviewSync = null;

  const registerSelect = (select) => { secretSelects.push(select); };

  const refreshSecretSelects = () => {
    secretSelects = secretSelects.filter((select) => select.isConnected);
    const choices = secretChoices(secretNames);
    for (const select of secretSelects) {
      const current = select.value;
      const items = current && !choices.some((item) => item.value === current)
        ? [{ value: current, label: current }, ...choices]
        : choices;
      select.replaceChildren(...items.map((item) => el("option", { value: item.value }, item.label)));
      select.value = current;
    }
  };

  const syncConfigControls = () => {
    if (previewBtn) {
      previewBtn.disabled = !canPreview(state);
      previewBtn.textContent = state.previewLoading
        ? "Previewing…"
        : (state.mode === FLOW_MODES.UPDATE ? "Refresh preview" : "Preview");
    }
    if (loadPluginsBtn) {
      loadPluginsBtn.disabled = state.marketplace.loading || state.previewLoading || state.submitting;
      loadPluginsBtn.textContent = state.marketplace.loading ? "Loading…" : "Load plugins";
    }
    if (previewErrorEl) previewErrorEl.textContent = state.previewError || "";
  };

  const renderCatalogArea = () => {
    if (!catalogSlot) return;
    const content = renderCatalogPlugins(state.marketplace, (pluginName) => {
      state = selectPlugin(state, pluginName);
      syncConfigControls();
      renderPreviewArea();
    });
    catalogSlot.replaceChildren(...(content ? [content] : []));
  };

  const runCatalogLoad = async () => {
    const locationSpec = buildCatalogLocation(state);
    if (locationSpec.error) {
      state = applyCatalogFailed(state, locationSpec.error, state.marketplace.catalogToken);
      renderCatalogArea();
      syncConfigControls();
      return;
    }
    state = startCatalogLoad(state);
    const token = state.marketplace.catalogToken;
    renderCatalogArea();
    renderPreviewArea();
    syncConfigControls();
    try {
      const catalog = await api.sourceCatalog(locationSpec);
      if (!mounted) return;
      const next = applyCatalogLoaded(state, catalog, token);
      if (next === state) return;
      state = next;
    } catch (error) {
      if (!mounted) return;
      const next = applyCatalogFailed(state, error.message, token);
      if (next === state) return;
      state = next;
    }
    renderCatalogArea();
    syncConfigControls();
  };

  const runPreview = async () => {
    const origin = buildFlowOrigin(state);
    if (origin.error) {
      state = applyPreviewFailed(state, origin.error, state.previewToken);
      syncConfigControls();
      renderPreviewArea();
      return;
    }
    state = startPreview(state);
    const token = state.previewToken;
    syncConfigControls();
    renderPreviewArea();
    try {
      const preview = await api.previewSource(origin, state.sourceId);
      if (!mounted) return;
      const next = applyPreviewLoaded(state, preview, token);
      if (next === state) return;
      state = next;
    } catch (error) {
      if (!mounted) return;
      const next = applyPreviewFailed(state, error.message, token);
      if (next === state) return;
      state = next;
    }
    syncConfigControls();
    renderPreviewArea();
  };

  const runSubmit = async () => {
    if (!canSubmit(state)) return;
    const body = buildSubmitRequest(state);
    if (!body) return;
    const caller = SUBMIT_CALLERS[state.mode];
    state = startSubmit(state);
    activePreviewSync?.(state);
    syncConfigControls();
    try {
      const result = await caller(state, body);
      if (!mounted) return;
      state = applySubmitSucceeded(state);
      onSaved?.(result?.source || { id: state.sourceId });
    } catch (error) {
      if (!mounted) return;
      state = applySubmitFailed(state, error.message);
      activePreviewSync?.(state);
      syncConfigControls();
    }
  };

  const renderPreviewArea = () => {
    activePreviewSync = null;
    if (state.previewLoading) {
      previewSlot.replaceChildren(loadingState("Loading preview…"));
      return;
    }
    if (!state.preview) {
      if (state.mode === FLOW_MODES.UPDATE && state.previewError) {
        const retry = el("button", { class: "btn btn-sm", type: "button", onclick: runPreview }, "Retry");
        previewSlot.replaceChildren(errorState(state.previewError, retry));
      } else {
        previewSlot.replaceChildren();
      }
      return;
    }
    const view = renderPreviewView(state, {
      onSkillToggle: (path, include) => { state = setSkillIncluded(state, path, include); activePreviewSync?.(state); },
      onSkillRename: (path, name) => { state = setSkillName(state, path, name); activePreviewSync?.(state); },
      onDraftToggle: (name, include) => { state = setDraftIncluded(state, name, include); activePreviewSync?.(state); },
      onLocalChange: (choice) => { state = setLocalChanges(state, choice); activePreviewSync?.(state); },
      onSubmit: runSubmit,
    });
    activePreviewSync = view.sync;
    previewSlot.replaceChildren(...view.nodes);
  };

  const onFieldChange = (kind, name, value) => {
    state = setField(state, kind, name, value);
    renderPreviewArea();
    syncConfigControls();
  };

  const onCatalogEdit = (catalogKind, name, value) => {
    state = setCatalogField(state, catalogKind, name, value);
    renderCatalogArea();
    renderPreviewArea();
    syncConfigControls();
  };

  const CATALOG_RENDERERS = {
    github: () => githubFieldsGrid(state.marketplace.github, secretNames, (n, v) => onCatalogEdit("github", n, v), registerSelect),
    local: () => localFolderField(state.marketplace.local.path, "/path/to/marketplace", (v) => onCatalogEdit("local", "path", v)),
  };

  const KIND_RENDERERS = {
    github: () => githubFieldsGrid(state.github, secretNames, (n, v) => onFieldChange("github", n, v), registerSelect),
    marketplace: () => {
      const catalogFieldsSlot = el("div", { class: "source-catalog-fields" });
      catalogSlot = el("div", { class: "source-catalog-slot" });
      loadPluginsBtn = el("button", { class: "btn", type: "button", onclick: runCatalogLoad }, "Load plugins");
      const drawCatalogFields = () => {
        const renderer = CATALOG_RENDERERS[state.marketplace.catalogKind];
        catalogFieldsSlot.replaceChildren(...(renderer ? [renderer()] : []));
      };
      const catalogSwitch = segmentedControl({
        label: "Catalog location",
        options: CATALOG_KINDS,
        value: state.marketplace.catalogKind,
        onChange: (next) => {
          state = setCatalogKind(state, next);
          drawCatalogFields();
          renderCatalogArea();
          renderPreviewArea();
          syncConfigControls();
        },
      });
      drawCatalogFields();
      renderCatalogArea();
      return el("div", { class: "form" },
        fieldGroup("Catalog location", catalogSwitch),
        catalogFieldsSlot,
        el("div", { class: "inline-actions" }, loadPluginsBtn),
        catalogSlot);
    },
    npm: () => npmFieldsGrid(state.npm, (n, v) => onFieldChange("npm", n, v)),
    local: () => localFolderField(state.local.path, "/path/to/skills", (v) => onFieldChange("local", "path", v)),
  };

  if (state.mode === FLOW_MODES.UPDATE) {
    previewBtn = el("button", { class: "btn btn-sm", type: "button", onclick: runPreview }, "Refresh preview");
    configSlot.replaceChildren(
      el("dl", { class: "kv" },
        el("dt", {}, "Origin"),
        el("dd", { class: "mono" }, sourceLabel(state.source)),
        el("dt", {}, "Current"),
        el("dd", {}, state.source?.version ? el("span", { class: "chip" }, state.source.version) : "—")),
      el("div", { class: "inline-actions" }, previewBtn));
    syncConfigControls();
    runPreview();
  } else {
    const fieldsSlot = el("div", { class: "source-kind-fields" });
    previewBtn = el("button", { class: "btn", type: "button", onclick: runPreview }, "Preview");
    previewErrorEl = errorLine(state.previewError);
    const drawKindFields = () => {
      catalogSlot = null;
      loadPluginsBtn = null;
      const renderer = KIND_RENDERERS[state.kind];
      fieldsSlot.replaceChildren(...(renderer ? [renderer()] : []));
      syncConfigControls();
    };
    const kindSwitch = segmentedControl({
      label: "Source kind",
      options: SOURCE_KINDS,
      value: state.kind,
      onChange: (next) => { state = setKind(state, next); drawKindFields(); renderPreviewArea(); },
    });
    drawKindFields();
    configSlot.replaceChildren(el("div", { class: "form" },
      fieldGroup("Source kind", kindSwitch),
      fieldsSlot,
      el("div", { class: "inline-actions" }, previewBtn),
      previewErrorEl));
  }

  // Secrets 一覧は非同期で読み込み、取得できたらトークン選択肢へ反映する (失敗しても公開リポジトリは使える)。
  api.secrets().then((data) => {
    if (!mounted) return;
    secretNames = (data?.secrets || []).map((secret) => secret.name).filter(Boolean).sort();
    refreshSecretSelects();
  }).catch(() => {});

  return { node: root, isDirty: () => state.dirty, dispose: () => { mounted = false; } };
}

/** 新規ソース追加フロー (`#/sources/new`) を生成する。 */
export function createAddFlow({ onSaved = null } = {}) {
  return renderFlow(createAddState(), { onSaved });
}

/** 既存ソース更新フロー (`#/sources/<id>/update`) を生成する。 */
export function createUpdateFlow({ source, onSaved = null } = {}) {
  return renderFlow(createUpdateState(source), { onSaved });
}
