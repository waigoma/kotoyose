// 追加・更新ウィザード (11b) の DOM 非依存ステートマシンとポリシー定義。
// 描画や API 呼び出しは行わず、純粋な状態遷移とペイロード組み立てだけを担う。

import {
  buildOrigin,
  installBody,
  selectionConflictMap,
  selectionConflicts,
  selectionFromPreview,
  updateBody,
} from "./model.js";

export const FLOW_MODES = { ADD: "add", UPDATE: "update" };

export const SOURCE_KINDS = [
  { value: "github", label: "GitHub" },
  { value: "marketplace", label: "Claude marketplace" },
  { value: "npm", label: "npm" },
  { value: "local", label: "Local folder" },
];

export const CATALOG_KINDS = [
  { value: "github", label: "GitHub" },
  { value: "local", label: "Local folder" },
];

export const LAYOUT_LABELS = {
  claude_plugin: "Claude plugin",
  single_skill: "Single skill",
  skill_collection: "Skill collection",
};

export const CONFLICT_LABELS = {
  exists: "Name in use",
  other_source: "Name in use (another source)",
  invalid_name: "Invalid skill name",
  duplicate: "Duplicate name in selection",
};

export const LOCAL_CHANGE_CHOICES = [
  { value: "keep", label: "Keep my version" },
  { value: "overwrite", label: "Overwrite" },
];

export const PLUGIN_SOURCE_LABELS = {
  relative: "Catalog folder",
  github: "GitHub",
  npm: "npm",
};

export const MODE_COPY = {
  [FLOW_MODES.ADD]: { submitLabel: "Install", submittingLabel: "Installing…" },
  [FLOW_MODES.UPDATE]: { submitLabel: "Update", submittingLabel: "Updating…" },
};

const VALID_KINDS = new Set(SOURCE_KINDS.map((item) => item.value));
const DIRECT_FIELD_KINDS = new Set(["github", "npm", "local"]);
const VALID_CATALOG_KINDS = new Set(CATALOG_KINDS.map((item) => item.value));
const VALID_LOCAL_CHOICES = new Set(LOCAL_CHANGE_CHOICES.map((item) => item.value));

const emptyGithub = () => ({ repo: "", path: "", reference: "", token_secret: "" });
const emptyLocal = () => ({ path: "" });
const emptyMarketplace = () => ({
  catalogKind: "github",
  github: emptyGithub(),
  local: emptyLocal(),
  catalog: null,
  selectedPlugin: "",
  catalogToken: 0,
  loading: false,
  error: null,
});

const baseState = () => ({
  mode: FLOW_MODES.ADD,
  sourceId: null,
  source: null,
  kind: "github",
  github: emptyGithub(),
  marketplace: emptyMarketplace(),
  npm: { package: "", path: "" },
  local: emptyLocal(),
  previewToken: 0,
  preview: null,
  selection: null,
  localChanges: null,
  previewLoading: false,
  previewError: null,
  submitting: false,
  submitError: null,
  dirty: false,
});

// プレビュー結果と進行中プレビューのトークンを無効化する。
const clearPreview = (state) => ({
  ...state,
  previewToken: state.previewToken + 1,
  preview: null,
  selection: null,
  localChanges: null,
  previewLoading: false,
  previewError: null,
  submitError: null,
});

// 進行中のカタログ取得だけを無効化する (既読カタログは保持)。
const cancelCatalogLoad = (marketplace) => ({
  ...marketplace,
  catalogToken: marketplace.catalogToken + 1,
  loading: false,
});

// カタログの読み込み結果・選択・進行中トークンをすべて破棄する。
const resetCatalog = (marketplace, patch = {}) => ({
  ...marketplace,
  catalogToken: marketplace.catalogToken + 1,
  loading: false,
  catalog: null,
  selectedPlugin: "",
  error: null,
  ...patch,
});

/** 新規追加モードの初期状態を返す。 */
export const createAddState = () => baseState();

/** 更新モードの初期状態を既存ソースから組み立てる。 */
export function createUpdateState(source) {
  const origin = source?.origin || {};
  const kind = VALID_KINDS.has(origin.kind) ? origin.kind : "github";
  return {
    ...baseState(),
    mode: FLOW_MODES.UPDATE,
    sourceId: source?.id || null,
    source: source || null,
    kind,
  };
}

/** ソース種別を切り替える。不正な種別や同一種別なら状態を変えない。 */
export function setKind(state, kind) {
  if (!VALID_KINDS.has(kind) || state.kind === kind) return state;
  return clearPreview({
    ...state,
    kind,
    marketplace: cancelCatalogLoad(state.marketplace),
  });
}

/** GitHub / npm / local の入力フィールドを更新し、古いプレビューを破棄する。 */
export function setField(state, kind, field, value) {
  if (!DIRECT_FIELD_KINDS.has(kind)) return state;
  return clearPreview({ ...state, dirty: true, [kind]: { ...state[kind], [field]: value } });
}

/** Marketplace のカタログ種別 (github / local) を切り替える。 */
export function setCatalogKind(state, catalogKind) {
  if (!VALID_CATALOG_KINDS.has(catalogKind) || state.marketplace.catalogKind === catalogKind) return state;
  return clearPreview({
    ...state,
    marketplace: resetCatalog(state.marketplace, { catalogKind }),
  });
}

/** Marketplace カタログの入力フィールドを更新し、読み込み済み一覧とプレビューを破棄する。 */
export function setCatalogField(state, catalogKind, field, value) {
  if (!VALID_CATALOG_KINDS.has(catalogKind)) return state;
  return clearPreview({
    ...state,
    dirty: true,
    marketplace: resetCatalog(state.marketplace, {
      [catalogKind]: { ...state.marketplace[catalogKind], [field]: value },
    }),
  });
}

export const startCatalogLoad = (state) => clearPreview({
  ...state,
  marketplace: resetCatalog(state.marketplace, { loading: true }),
});

/** トークンが最新の読み込み中カタログ応答だけを反映する。 */
export function applyCatalogLoaded(state, catalog, token) {
  if (token !== state.marketplace.catalogToken || !state.marketplace.loading) return state;
  return clearPreview({
    ...state,
    marketplace: {
      ...state.marketplace,
      loading: false,
      error: null,
      catalog: catalog || { name: "", plugins: [] },
      selectedPlugin: "",
    },
  });
}

/** トークンが最新のカタログ失敗だけを反映する。 */
export function applyCatalogFailed(state, message, token) {
  if (token !== state.marketplace.catalogToken) return state;
  return {
    ...state,
    marketplace: {
      ...state.marketplace,
      loading: false,
      error: String(message || "Could not load marketplace catalog."),
    },
  };
}

/** 対応済みのプラグインだけを選択できる。非対応プラグインは無視する。 */
export function selectPlugin(state, pluginName) {
  const chosen = (state.marketplace.catalog?.plugins || []).find((plugin) => plugin.name === pluginName);
  if (!chosen || !chosen.supported) return state;
  return clearPreview({ ...state, dirty: true, marketplace: { ...state.marketplace, selectedPlugin: chosen.name } });
}

/** Marketplace カタログ取得用の `CatalogLocation` を組み立てる。 */
export function buildCatalogLocation(state) {
  const kind = state.marketplace.catalogKind;
  return buildOrigin(kind, state.marketplace[kind]);
}

const ORIGIN_READERS = {
  github: (state) => buildOrigin("github", state.github),
  npm: (state) => buildOrigin("npm", state.npm),
  local: (state) => buildOrigin("local", state.local),
  marketplace: (state) => {
    if (!state.marketplace.selectedPlugin) return { error: "Load plugins and choose a supported plugin first." };
    const catalogKind = state.marketplace.catalogKind;
    return buildOrigin("marketplace", {
      catalog: { kind: catalogKind, ...state.marketplace[catalogKind] },
      plugin: state.marketplace.selectedPlugin,
    });
  },
};

/** 現在の入力 (更新モードでは常に保存済み origin) から `SourceSpec` を組み立てる。 */
export function buildFlowOrigin(state) {
  if (state.mode === FLOW_MODES.UPDATE && state.source?.origin) return state.source.origin;
  const reader = ORIGIN_READERS[state.kind];
  return reader ? reader(state) : { error: `Unsupported source kind: ${String(state.kind)}` };
}

export const startPreview = (state) => ({
  ...clearPreview(state),
  previewLoading: true,
});

/** トークンが最新の読み込み中プレビュー応答だけを反映する (dirty は変えない)。 */
export function applyPreviewLoaded(state, preview, token) {
  if (token !== state.previewToken || !state.previewLoading) return state;
  return {
    ...state,
    preview,
    selection: selectionFromPreview(preview),
    localChanges: null,
    previewLoading: false,
    previewError: null,
    submitError: null,
  };
}

/** トークンが最新のプレビュー失敗だけを反映する。 */
export function applyPreviewFailed(state, message, token) {
  if (token !== state.previewToken) return state;
  return {
    ...state,
    previewLoading: false,
    previewError: String(message || "Preview failed."),
  };
}

const patchSelection = (state, key, match, patch) => {
  if (!state.selection) return state;
  return {
    ...state,
    dirty: true,
    submitError: null,
    selection: {
      ...state.selection,
      [key]: state.selection[key].map((item) => (match(item) ? { ...item, ...patch } : item)),
    },
  };
};

export const setSkillIncluded = (state, sourcePath, include) =>
  patchSelection(state, "skills", (item) => item.source_path === sourcePath, { include: Boolean(include) });

export const setSkillName = (state, sourcePath, name) =>
  patchSelection(state, "skills", (item) => item.source_path === sourcePath, { name });

export const setDraftIncluded = (state, draftName, include) =>
  patchSelection(state, "drafts", (item) => item.name === draftName, { include: Boolean(include) });

export function setLocalChanges(state, choice) {
  return VALID_LOCAL_CHOICES.has(choice) ? { ...state, dirty: true, localChanges: choice, submitError: null } : state;
}

export const startSubmit = (state) => ({ ...state, submitting: true, submitError: null });
export const applySubmitFailed = (state, message) => ({ ...state, submitting: false, submitError: String(message || "Request failed.") });
export const applySubmitSucceeded = (state) => ({ ...state, submitting: false, submitError: null, dirty: false });

/** プレビューの layout コードを人間向けラベルへ変換する。 */
export function layoutLabel(layout) {
  if (!layout) return "";
  return Object.hasOwn(LAYOUT_LABELS, layout) ? LAYOUT_LABELS[layout] : String(layout);
}

/** Marketplace プラグインのソース種別表示文字列。非対応時は種別を併記する。 */
export function pluginSourceLabel(plugin) {
  const source = plugin?.source ? String(plugin.source) : "";
  if (!plugin?.supported) return source && source !== "unsupported" ? `Unsupported (${source})` : "Unsupported";
  return Object.hasOwn(PLUGIN_SOURCE_LABELS, source) ? PLUGIN_SOURCE_LABELS[source] : source;
}

/** 含めるスキルごとに現在の競合・不正名・重複理由 (`source_path -> message`) を返す。 */
export function skillConflictReasons(selection, preview) {
  const reasons = new Map();
  for (const [sourcePath, entry] of selectionConflictMap(selection, preview)) {
    reasons.set(sourcePath, CONFLICT_LABELS[entry.code] || CONFLICT_LABELS.exists);
  }
  return reasons;
}

/** 含める対象のうちローカル編集済み (`modified: true`) なスキル名の一覧を返す。 */
export function modifiedSkillNames(preview, selection = null) {
  const includedPaths = selection?.skills
    ? new Set(selection.skills.filter((item) => item.include).map((item) => item.source_path))
    : null;
  return (preview?.skills || [])
    .filter((skill) => Boolean(skill.modified) && (!includedPaths || includedPaths.has(skill.source_path)))
    .map((skill) => skill.name);
}

/** 更新モードかつ含める対象にローカル編集済みスキルが存在する場合に Keep / Overwrite 選択を必須とする。 */
export const requiresLocalChangesChoice = (state) =>
  state.mode === FLOW_MODES.UPDATE && modifiedSkillNames(state.preview, state.selection).length > 0;

const KIND_CAN_PREVIEW = {
  marketplace: (state) => Boolean(state.marketplace.selectedPlugin),
};

/** プレビュー実行ボタンを有効にできるか。 */
export function canPreview(state) {
  if (state.previewLoading || state.submitting || state.marketplace.loading) return false;
  const rule = state.mode === FLOW_MODES.ADD ? KIND_CAN_PREVIEW[state.kind] : null;
  return rule ? rule(state) : true;
}

/** Install / Update 実行ボタンを有効にできるか。 */
export function canSubmit(state) {
  if (!state.preview || state.previewLoading || state.submitting) return false;
  if (selectionConflicts(state.selection, state.preview).length > 0) return false;
  if (requiresLocalChangesChoice(state) && !state.localChanges) return false;
  return true;
}

const SUBMIT_BUILDERS = {
  [FLOW_MODES.ADD]: (state) => installBody(state.preview, state.selection),
  [FLOW_MODES.UPDATE]: (state) => updateBody(
    state.preview,
    state.selection,
    requiresLocalChangesChoice(state) ? state.localChanges : null,
  ),
};

/** 現在のモードに応じた Install / Update API リクエストボディを組み立てる。送信不可なら null。 */
export function buildSubmitRequest(state) {
  if (!canSubmit(state)) return null;
  const builder = SUBMIT_BUILDERS[state.mode];
  return builder ? builder(state) : null;
}
