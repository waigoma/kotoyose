// 追加・更新ウィザード (11b) の DOM 非依存ステートマシンとポリシー定義。
// 描画や API 呼び出しは行わず、純粋な状態遷移とペイロード組み立てだけを担う。

import {
  buildOrigin,
  installBody,
  isValidSlug,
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
  preview: null,
  selection: null,
  localChanges: null,
  previewLoading: false,
  previewError: null,
  submitting: false,
  submitError: null,
  dirty: false,
});

const githubFromOrigin = (origin) => ({
  repo: origin.repo || "",
  path: origin.path || "",
  reference: origin.reference || "",
  token_secret: origin.token_secret || "",
});

const ORIGIN_EXTRACTORS = {
  github: (origin) => ({ github: githubFromOrigin(origin) }),
  npm: (origin) => ({
    npm: {
      package: origin.version ? `${origin.package || ""}@${origin.version}` : (origin.package || ""),
      path: origin.path || "",
    },
  }),
  local: (origin) => ({ local: { path: origin.path || "" } }),
  marketplace: (origin) => {
    const cat = origin.catalog || { kind: "github" };
    const catalogKind = VALID_CATALOG_KINDS.has(cat.kind) ? cat.kind : "github";
    return {
      marketplace: {
        ...emptyMarketplace(),
        catalogKind,
        github: catalogKind === "github" ? githubFromOrigin(cat) : emptyGithub(),
        local: catalogKind === "local" ? { path: cat.path || "" } : emptyLocal(),
        selectedPlugin: origin.plugin || "",
      },
    };
  },
};

const clearPreview = (state) => ({
  ...state,
  preview: null,
  selection: null,
  localChanges: null,
  previewError: null,
  submitError: null,
});

/** 新規追加モードの初期状態を返す。 */
export const createAddState = () => baseState();

/** 更新モードの初期状態を既存ソースから組み立てる。 */
export function createUpdateState(source) {
  const origin = source?.origin || {};
  const kind = VALID_KINDS.has(origin.kind) ? origin.kind : "github";
  const extractor = ORIGIN_EXTRACTORS[kind];
  return {
    ...baseState(),
    mode: FLOW_MODES.UPDATE,
    sourceId: source?.id || null,
    source: source || null,
    kind,
    ...(extractor ? extractor(origin) : {}),
  };
}

/** ソース種別を切り替える。不正な種別や同一種別なら状態を変えない。 */
export function setKind(state, kind) {
  if (!VALID_KINDS.has(kind) || state.kind === kind) return state;
  return clearPreview({ ...state, kind });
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
    marketplace: { ...state.marketplace, catalogKind, catalog: null, selectedPlugin: "", error: null },
  });
}

/** Marketplace カタログの入力フィールドを更新し、読み込み済み一覧とプレビューを破棄する。 */
export function setCatalogField(state, catalogKind, field, value) {
  if (!VALID_CATALOG_KINDS.has(catalogKind)) return state;
  return clearPreview({
    ...state,
    dirty: true,
    marketplace: {
      ...state.marketplace,
      [catalogKind]: { ...state.marketplace[catalogKind], [field]: value },
      catalog: null,
      selectedPlugin: "",
      error: null,
    },
  });
}

export const startCatalogLoad = (state) => clearPreview({
  ...state,
  marketplace: { ...state.marketplace, loading: true, error: null, catalog: null, selectedPlugin: "" },
});

export const applyCatalogLoaded = (state, catalog) => clearPreview({
  ...state,
  marketplace: { ...state.marketplace, loading: false, error: null, catalog: catalog || { name: "", plugins: [] }, selectedPlugin: "" },
});

export const applyCatalogFailed = (state, message) => ({
  ...state,
  marketplace: { ...state.marketplace, loading: false, error: String(message || "Could not load marketplace catalog.") },
});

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

/** 現在の入力 (または未編集の更新元) から `SourceSpec` を組み立てる。 */
export function buildFlowOrigin(state) {
  if (state.mode === FLOW_MODES.UPDATE && state.source?.origin && !state.dirty) return state.source.origin;
  const reader = ORIGIN_READERS[state.kind];
  return reader ? reader(state) : { error: `Unsupported source kind: ${String(state.kind)}` };
}

export const startPreview = (state) => ({ ...state, previewLoading: true, previewError: null, submitError: null });

export const applyPreviewLoaded = (state, preview) => ({
  ...state,
  preview,
  selection: selectionFromPreview(preview),
  localChanges: null,
  previewLoading: false,
  previewError: null,
  submitError: null,
  dirty: true,
});

export const applyPreviewFailed = (state, message) => ({
  ...state,
  previewLoading: false,
  previewError: String(message || "Preview failed."),
});

const patchSelection = (state, key, match, patch) => {
  if (!state.selection) return state;
  return {
    ...state,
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
  return VALID_LOCAL_CHOICES.has(choice) ? { ...state, localChanges: choice, submitError: null } : state;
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
  const previewByPath = new Map((preview?.skills || []).map((skill) => [skill.source_path, skill]));
  const included = (selection?.skills || []).filter((skill) => skill.include);
  const counts = new Map();
  for (const item of included) {
    const trimmed = String(item.name || "").trim();
    if (trimmed) counts.set(trimmed, (counts.get(trimmed) || 0) + 1);
  }
  const reasons = new Map();
  for (const item of included) {
    const trimmed = String(item.name || "").trim();
    const orig = previewByPath.get(item.source_path);
    if (orig?.conflict && trimmed === orig.name) {
      reasons.set(item.source_path, CONFLICT_LABELS[orig.conflict] || CONFLICT_LABELS.exists);
    } else if (!isValidSlug(trimmed)) {
      reasons.set(item.source_path, CONFLICT_LABELS.invalid_name);
    } else if ((counts.get(trimmed) || 0) > 1) {
      reasons.set(item.source_path, CONFLICT_LABELS.duplicate);
    }
  }
  return reasons;
}

/** ローカル編集済み (`modified: true`) スキル名の一覧を返す。 */
export const modifiedSkillNames = (preview) =>
  (preview?.skills || []).filter((skill) => Boolean(skill.modified)).map((skill) => skill.name);

/** 更新モードかつローカル編集済みスキルが存在する場合に Keep / Overwrite 選択を必須とする。 */
export const requiresLocalChangesChoice = (state) =>
  state.mode === FLOW_MODES.UPDATE && modifiedSkillNames(state.preview).length > 0;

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
  [FLOW_MODES.UPDATE]: (state) => updateBody(state.preview, state.selection, state.localChanges),
};

/** 現在のモードに応じた Install / Update API リクエストボディを組み立てる。 */
export function buildSubmitRequest(state) {
  const builder = SUBMIT_BUILDERS[state.mode];
  return builder ? builder(state) : null;
}
