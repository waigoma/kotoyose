// Pure data, validation, and projection helpers for the Sources page (no DOM access).

const GITHUB_REPO_RE = /^[A-Za-z0-9-]{1,39}\/[A-Za-z0-9._-]{1,100}$/;
const NPM_PACKAGE_RE = /^(@[a-z0-9-~][a-z0-9-._~]*\/)?[a-z0-9-~][a-z0-9-._~]*$/;
const NPM_TAG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;
const PLUGIN_RE = /^[A-Za-z0-9._-]{1,128}$/;
const SLUG_RE = /^[A-Za-z0-9._-]+$/;
const FORBIDDEN_REF_CHARS_RE = /[\s~^:?*[\\\x00-\x1f\x7f]/;
const CONTROL_CHARS_RE = /[\x00-\x1f\x7f]/;

const MAX_PATH_BYTES = 512;
const MAX_REF_LEN = 255;
const MAX_NPM_PACKAGE_LEN = 214;
const MAX_SECRET_NAME_LEN = 128;
const UTF8 = new TextEncoder();

function trimText(value) {
  return typeof value === "string" ? value.trim() : "";
}

function validateRepo(repo) {
  if (!GITHUB_REPO_RE.test(repo)) {
    return "Repository must be owner/repo.";
  }
  const name = repo.split("/")[1];
  if (name === "." || name === "..") {
    return "Repository name is invalid.";
  }
  return null;
}

function normalizeRelativePath(raw) {
  const trimmed = trimText(raw).replace(/\/+$/, "");
  if (!trimmed) return { value: null };
  if (UTF8.encode(trimmed).length > MAX_PATH_BYTES) {
    return { error: `Folder path exceeds ${MAX_PATH_BYTES} bytes.` };
  }
  if (trimmed.includes("\\") || trimmed.includes(":") || CONTROL_CHARS_RE.test(trimmed)) {
    return { error: "Folder path contains forbidden characters." };
  }
  const segments = trimmed.split("/");
  if (segments.some((seg) => !seg || seg === "." || seg === "..")) {
    return { error: "Folder path must be relative with no empty, '.' or '..' segments." };
  }
  return { value: trimmed };
}

function validateReference(raw) {
  const value = trimText(raw);
  if (!value) return { value: null };
  if (
    value.length > MAX_REF_LEN ||
    value.startsWith("-") ||
    value.startsWith("/") ||
    value.includes("..") ||
    FORBIDDEN_REF_CHARS_RE.test(value)
  ) {
    return { error: "Reference is not a valid Git branch, tag, or commit." };
  }
  return { value };
}

function validateTokenSecret(raw) {
  const value = trimText(raw);
  if (!value) return { value: null };
  if (
    value.length > MAX_SECRET_NAME_LEN ||
    value.includes("/") ||
    value.includes("\\") ||
    value.includes("..") ||
    CONTROL_CHARS_RE.test(value)
  ) {
    return { error: "Token secret name is invalid." };
  }
  return { value };
}

function validateNpmVersion(raw) {
  const value = trimText(raw);
  if (!value) return { value: null };
  if (!SEMVER_RE.test(value) && !NPM_TAG_RE.test(value)) {
    return { error: "Version must be a semver or dist-tag." };
  }
  return { value };
}

export function isValidSlug(name) {
  return (
    typeof name === "string" &&
    name.length > 0 &&
    name !== "." &&
    !name.includes("..") &&
    SLUG_RE.test(name)
  );
}

/** Parse `o/r`, `o/r.git`, `https://github.com/o/r`, or `https://github.com/o/r/tree/<ref>/<path…>`. */
export function parseGithubInput(text) {
  const raw = trimText(text);
  if (!raw) return { error: "Enter a GitHub repository (owner/repo or URL)." };

  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(raw)) {
    let url;
    try {
      url = new URL(raw);
    } catch {
      return { error: "Invalid GitHub URL." };
    }
    if (url.protocol !== "https:" || url.hostname !== "github.com" || url.port || url.username || url.password) {
      return { error: "Only https://github.com repositories are supported." };
    }
    const rawAfterHost = raw.slice("https://github.com".length).split(/[?#]/)[0];
    if (rawAfterHost && !rawAfterHost.startsWith("/")) {
      return { error: "Invalid GitHub URL." };
    }
    const stripped = rawAfterHost.replace(/^\/+|\/+$/g, "");
    const rawSegments = stripped ? stripped.split("/") : [];
    let segments;
    try {
      segments = rawSegments.map((seg) => decodeURIComponent(seg));
    } catch {
      return { error: "Invalid URL encoding in GitHub path." };
    }
    if (segments.length === 2) {
      const repo = `${segments[0]}/${segments[1].replace(/\.git$/, "")}`;
      const repoError = validateRepo(repo);
      if (repoError) return { error: repoError };
      return { repo, path: null, reference: null };
    }
    if (segments.length >= 4 && segments[2] === "tree") {
      const repo = `${segments[0]}/${segments[1]}`;
      const repoError = validateRepo(repo);
      if (repoError) return { error: repoError };
      const refRes = validateReference(segments[3]);
      if (refRes.error || !refRes.value) {
        return { error: refRes.error || "Missing branch or tag after /tree/." };
      }
      const pathRes = normalizeRelativePath(segments.slice(4).join("/"));
      if (pathRes.error) return { error: pathRes.error };
      return { repo, path: pathRes.value, reference: refRes.value };
    }
    return { error: "Use https://github.com/owner/repo or .../tree/<ref>/<path>." };
  }

  const repo = raw.replace(/\.git$/, "");
  const repoError = validateRepo(repo);
  if (repoError) return { error: repoError };
  return { repo, path: null, reference: null };
}

/** Parse `@scope/name@1.2.3`, `@scope/name`, `name@1.2.3`, or `name`. */
export function parseNpmInput(text) {
  const raw = trimText(text);
  if (!raw) return { error: "Enter an npm package name." };

  let pkg;
  let rawVersion = null;
  if (raw.startsWith("@")) {
    const slash = raw.indexOf("/");
    if (slash === -1) return { error: "Scoped npm package must be @scope/name." };
    const at = raw.indexOf("@", slash + 1);
    if (at === -1) {
      pkg = raw;
    } else {
      pkg = raw.slice(0, at);
      rawVersion = raw.slice(at + 1);
      if (!rawVersion) return { error: "Missing version after '@'." };
    }
  } else {
    const at = raw.indexOf("@");
    if (at === -1) {
      pkg = raw;
    } else {
      pkg = raw.slice(0, at);
      rawVersion = raw.slice(at + 1);
      if (!rawVersion) return { error: "Missing version after '@'." };
    }
  }

  if (pkg.length > MAX_NPM_PACKAGE_LEN || !NPM_PACKAGE_RE.test(pkg)) {
    return { error: "Invalid npm package name (must be lowercase)." };
  }
  if (rawVersion !== null) {
    const verRes = validateNpmVersion(rawVersion);
    if (verRes.error) return { error: verRes.error };
    return { package: pkg, version: verRes.value };
  }
  return { package: pkg, version: null };
}

function buildGithubOrigin(fields) {
  const parsed = parseGithubInput(fields?.repo);
  if (parsed.error) return parsed;

  const explicitPath = trimText(fields?.path);
  const pathRes = explicitPath ? normalizeRelativePath(explicitPath) : { value: parsed.path };
  if (pathRes.error) return { error: pathRes.error };

  const explicitRef = trimText(fields?.reference);
  const refRes = explicitRef ? validateReference(explicitRef) : { value: parsed.reference };
  if (refRes.error) return { error: refRes.error };

  const secretRes = validateTokenSecret(fields?.token_secret);
  if (secretRes.error) return { error: secretRes.error };

  return {
    kind: "github",
    repo: parsed.repo,
    ...(pathRes.value ? { path: pathRes.value } : {}),
    ...(refRes.value ? { reference: refRes.value } : {}),
    ...(secretRes.value ? { token_secret: secretRes.value } : {}),
  };
}

function buildNpmOrigin(fields) {
  const parsed = parseNpmInput(fields?.package);
  if (parsed.error) return parsed;

  const explicitVer = trimText(fields?.version);
  const verRes = explicitVer ? validateNpmVersion(explicitVer) : { value: parsed.version };
  if (verRes.error) return { error: verRes.error };

  const pathRes = normalizeRelativePath(fields?.path);
  if (pathRes.error) return { error: pathRes.error };

  return {
    kind: "npm",
    package: parsed.package,
    ...(verRes.value ? { version: verRes.value } : {}),
    ...(pathRes.value ? { path: pathRes.value } : {}),
  };
}

function buildLocalOrigin(fields) {
  const path = trimText(fields?.path);
  if (!path || !path.startsWith("/") || CONTROL_CHARS_RE.test(path)) {
    return { error: "Local path must be an absolute path." };
  }
  return { kind: "local", path };
}

const CATALOG_BUILDERS = {
  github: buildGithubOrigin,
  local: buildLocalOrigin,
};

function buildMarketplaceOrigin(fields) {
  const catalogFields = fields?.catalog;
  if (!catalogFields || typeof catalogFields !== "object") {
    return { error: "Marketplace catalog is required." };
  }
  const catalogBuilder = CATALOG_BUILDERS[catalogFields.kind];
  if (!catalogBuilder) {
    return { error: "Marketplace catalog must be github or local." };
  }
  const catalog = catalogBuilder(catalogFields);
  if (catalog.error) return catalog;

  const plugin = trimText(fields?.plugin);
  if (!PLUGIN_RE.test(plugin) || plugin === "." || plugin === "..") {
    return { error: "Plugin name is invalid." };
  }
  return { kind: "marketplace", catalog, plugin };
}

const ORIGIN_BUILDERS = {
  github: buildGithubOrigin,
  marketplace: buildMarketplaceOrigin,
  npm: buildNpmOrigin,
  local: buildLocalOrigin,
};

/** Build and validate a `SourceSpec` for `github | marketplace | npm | local`. */
export function buildOrigin(kind, fields) {
  const builder = ORIGIN_BUILDERS[kind];
  if (!builder) return { error: `Unsupported source kind: ${String(kind)}` };
  return builder(fields || {});
}

const ORIGIN_LABELERS = {
  github: (origin) => {
    const pathPart = origin.path ? `/${origin.path}` : "";
    const refPart = origin.reference ? `@${origin.reference}` : "";
    return `github:${origin.repo}${pathPart}${refPart}`;
  },
  npm: (origin) => {
    const verPart = origin.version ? `@${origin.version}` : "";
    const pathPart = origin.path ? `/${origin.path}` : "";
    return `npm:${origin.package}${verPart}${pathPart}`;
  },
  local: (origin) => `local:${origin.path}`,
  marketplace: (origin) => `marketplace:${originLabel(origin.catalog)} › ${origin.plugin}`,
};

/** Format a `SourceSpec` or `CatalogLocation` using the same rules as `SourceSpec::label()`. */
export function originLabel(origin) {
  if (!origin || typeof origin !== "object") return "";
  const formatter = ORIGIN_LABELERS[origin.kind];
  return formatter ? formatter(origin) : "";
}

const UPDATE_FORMATTERS = {
  up_to_date: () => ({ text: "Up to date", tone: "ok" }),
  available: (check) => ({
    text: check.latest ? `Update available: ${check.latest}` : "Update available",
    tone: "warn",
  }),
  unpinned: (check) => ({
    text: check.latest ? `Not pinned (latest ${check.latest})` : "Not pinned",
    tone: "muted",
  }),
  unknown: (check) => {
    const reason = check.reason ? String(check.reason) : "";
    return reason
      ? { text: `Check failed: ${reason}`, tone: "error", title: reason }
      : { text: "Check failed", tone: "error" };
  },
};

/** Map a `CheckView` (or null) to `{ text, tone, title? }`. */
export function updateLabel(check) {
  if (!check || !check.state) return { text: "Not checked", tone: "muted" };
  const formatter = UPDATE_FORMATTERS[check.state];
  return formatter ? formatter(check) : { text: String(check.state), tone: "muted" };
}

/**
 * Build the initial editable selection from a preview response. The server's `selected` leaves out what was left
 * out on the previous install or update; anything else (and an older server without the field) starts included.
 */
export function selectionFromPreview(preview) {
  return {
    skills: (preview?.skills || []).map((skill) => ({
      source_path: skill.source_path,
      name: skill.name,
      include: skill.selected !== false,
    })),
    drafts: (preview?.mcp_drafts || []).map((draft) => ({
      name: draft.name,
      include: draft.selected !== false,
    })),
  };
}

/** Return per-`source_path` conflict entries (`{ code, name }`) for included skills. */
export function selectionConflictMap(selection, preview) {
  const previewByPath = new Map((preview?.skills || []).map((skill) => [skill.source_path, skill]));
  const included = (selection?.skills || []).filter((skill) => skill.include);

  const counts = new Map();
  for (const item of included) {
    const name = trimText(item.name);
    if (name) counts.set(name, (counts.get(name) || 0) + 1);
  }

  const entries = new Map();
  for (const item of included) {
    const name = trimText(item.name);
    const orig = previewByPath.get(item.source_path);
    let code = null;
    if (orig?.conflict && name === orig.name) {
      code = orig.conflict;
    } else if (!isValidSlug(name)) {
      code = "invalid_name";
    } else if ((counts.get(name) || 0) > 1) {
      code = "duplicate";
    }
    if (code) {
      entries.set(item.source_path, {
        code,
        name: name || orig?.name || item.source_path || "",
      });
    }
  }
  return entries;
}

/** Return included skill names that still conflict (unchanged preview conflict, invalid slug, or duplicate). */
export function selectionConflicts(selection, preview) {
  const conflicts = new Set();
  for (const entry of selectionConflictMap(selection, preview).values()) {
    conflicts.add(entry.name);
  }
  return [...conflicts];
}

function selectedSkillsAndDrafts(selection) {
  return {
    skills: (selection?.skills || [])
      .filter((skill) => skill.include)
      .map((skill) => ({
        source_path: skill.source_path,
        name: trimText(skill.name),
      })),
    mcp_drafts: (selection?.drafts || [])
      .filter((draft) => draft.include)
      .map((draft) => draft.name),
  };
}

/** Build the `POST /admin/sources` request body from a preview and selection. */
export function installBody(preview, selection) {
  return {
    origin: preview.origin,
    resolved: preview.resolved,
    ...selectedSkillsAndDrafts(selection),
  };
}

/** Build the `POST /admin/sources/{id}/update` request body from a preview, selection, and local-changes choice. */
export function updateBody(preview, selection, localChanges = null) {
  const body = {
    resolved: preview.resolved,
    ...selectedSkillsAndDrafts(selection),
  };
  if (localChanges) body.local_changes = localChanges;
  return body;
}

/** Return a `(kind, name) => ItemView | null` lookup function from a `GET /admin/sources` payload. */
export function itemIndex(payload) {
  const items = payload?.items;
  return (kind, name) => {
    if ((kind !== "skills" && kind !== "mcps") || !name || !items || typeof items !== "object") {
      return null;
    }
    const bucket = items[kind];
    if (!bucket || typeof bucket !== "object") return null;
    return Object.hasOwn(bucket, name) ? bucket[name] : null;
  };
}

// 表示用の色調とルート対応表。一覧・詳細ビューはこの表を通して描画する。
const UPDATE_TONE_MAP = {
  ok: "positive",
  warn: "warning",
  error: "negative",
  muted: "",
};

const ITEM_ROUTES = {
  skill: "skills",
  mcp: "mcps",
};

const SERVER_SUMMARIES = {
  stdio: (server) => [server.command, ...(server.args || [])].filter(Boolean).join(" "),
  http: (server) => server.url || "",
  sse: (server) => server.url || "",
};

/** 取り込み元の表示名。サーバー由来の label を優先し、無ければ origin から組み立てる。 */
export function sourceLabel(source) {
  if (!source || typeof source !== "object") return "";
  return source.label || originLabel(source.origin) || source.id || "";
}

/** 取り込み元一覧を表示名順に並べ替えた新しい配列を返す。 */
export function sortSources(sources) {
  return [...(sources || [])].sort((a, b) => {
    const cmp = sourceLabel(a).localeCompare(sourceLabel(b));
    return cmp !== 0 ? cmp : String(a?.id || "").localeCompare(String(b?.id || ""));
  });
}

/** `2 skills · 1 MCP · 1 draft` 形式の件数サマリ。 */
export function itemsSummary(source) {
  const items = Array.isArray(source?.items) ? source.items : [];
  const drafts = Array.isArray(source?.drafts) ? source.drafts : [];
  const skills = items.filter((item) => item?.kind === "skill").length;
  const mcps = items.filter((item) => item?.kind === "mcp").length;
  const parts = [];
  if (skills > 0) parts.push(`${skills} ${skills === 1 ? "skill" : "skills"}`);
  if (mcps > 0) parts.push(`${mcps} ${mcps === 1 ? "MCP" : "MCPs"}`);
  if (drafts.length > 0) parts.push(`${drafts.length} ${drafts.length === 1 ? "draft" : "drafts"}`);
  return parts.length ? parts.join(" · ") : "No items";
}

/** 下書き MCP サーバーの接続先 (stdio はコマンド+引数、http/sse は URL) を 1 行で返す。 */
export function mcpServerSummary(server) {
  if (!server || typeof server !== "object") return "";
  const kind = server.type || (server.command ? "stdio" : server.url ? "http" : "");
  const formatter = SERVER_SUMMARIES[kind];
  return formatter ? formatter(server) : "";
}

/** `updateLabel` の結果を `statusChip` 向けの `{ tone, label, title }` に変換する。 */
export function updateBadge(check) {
  const info = updateLabel(check);
  return {
    tone: Object.hasOwn(UPDATE_TONE_MAP, info.tone) ? UPDATE_TONE_MAP[info.tone] : "",
    label: info.text,
    title: info.title || null,
  };
}

/** アイテム種別 (`skill` / `mcp`) をコンソールのルート名 (`skills` / `mcps`) に変換する。 */
export function itemRoute(kind) {
  return Object.hasOwn(ITEM_ROUTES, kind) ? ITEM_ROUTES[kind] : null;
}

/** 単一チェックの結果を対象ソースへ反映した新しい配列を返す。 */
export function applyCheckResult(sources, id, check) {
  return (sources || []).map((source) => (source.id === id ? { ...source, check } : source));
}

/** 一括チェックの結果 (`{ [id]: CheckView }`) を反映した新しい配列を返す。 */
export function applyCheckAllResults(sources, checks) {
  if (!checks || typeof checks !== "object") return [...(sources || [])];
  return (sources || []).map((source) => (
    Object.hasOwn(checks, source.id) ? { ...source, check: checks[source.id] } : source
  ));
}

/** 下書きを有効化したあとのソース配列 (draft 削除 + MCP アイテム追加) を返す。 */
export function applyDraftEnabled(sources, sourceId, draftName, enabledName) {
  return (sources || []).map((source) => {
    if (source.id !== sourceId) return source;
    const drafts = (source.drafts || []).filter((draft) => draft.name !== draftName);
    const items = [...(source.items || [])];
    if (enabledName && !items.some((item) => item.kind === "mcp" && item.name === enabledName)) {
      items.push({ kind: "mcp", name: enabledName, present: true, modified: false });
    }
    return { ...source, drafts, items };
  });
}

/** 下書きを破棄したあとのソース配列を返す。 */
export function applyDraftDiscarded(sources, sourceId, draftName) {
  return (sources || []).map((source) => (
    source.id === sourceId
      ? { ...source, drafts: (source.drafts || []).filter((draft) => draft.name !== draftName) }
      : source
  ));
}

const SOURCE_KIND_LABELS = {
  github: "GitHub",
  marketplace: "Marketplace",
  npm: "npm",
  local: "Local",
};

/** Skills / MCPs 一覧のソースチップ表示データを `ItemView` から組み立てる。 */
export function sourceChipInfo(view) {
  if (!view || typeof view !== "object") return null;
  const label = trimText(view.label);
  const colon = label.indexOf(":");
  const rawKind = colon > 0 ? label.slice(0, colon) : "";
  const kindText = Object.hasOwn(SOURCE_KIND_LABELS, rawKind)
    ? SOURCE_KIND_LABELS[rawKind]
    : (rawKind || "Source");
  const version = trimText(view.version);
  return {
    text: version ? `${kindText} · ${version}` : kindText,
    title: label || kindText,
    updateAvailable: view.update === "available",
  };
}

/** コンパクト行のツールチップに表示するソース情報。 */
export function sourceTooltip(view) {
  const info = sourceChipInfo(view);
  if (!info) return null;
  return [info.text, info.updateAvailable ? "Update available" : null].filter(Boolean).join(" · ");
}

/** ソース一覧から ID に一致する `SourceView` を返す。見つからなければ null。 */
export function sourceById(sources, id) {
  if (!id || !Array.isArray(sources)) return null;
  return sources.find((source) => source?.id === id) || null;
}

/** 全ソースの MCP 下書きをフラットに集め、名前順で返す (MCPs ページの下書き行用)。 */
export function collectMcpDrafts(sources) {
  if (!Array.isArray(sources)) return [];
  const entries = [];
  for (const source of sources) {
    if (!source || !Array.isArray(source.drafts)) continue;
    const fromLabel = sourceLabel(source);
    for (const draft of source.drafts) {
      if (!draft || !draft.name) continue;
      entries.push({
        source,
        draft,
        sourceLabel: fromLabel,
        summary: mcpServerSummary(draft.server),
        transport: draft.server?.type || "stdio",
      });
    }
  }
  return entries.sort((a, b) => (
    a.draft.name.localeCompare(b.draft.name)
    || a.sourceLabel.localeCompare(b.sourceLabel)
    || String(a.source?.id || "").localeCompare(String(b.source?.id || ""))
  ));
}

export const DECLARED_ORIGIN_KINDS = [
  { value: "npm", label: "npm" },
  { value: "github", label: "GitHub" },
];

const EMPTY_DECLARED_FIELDS = {
  kind: "npm",
  package: "",
  repo: "",
  version: "",
  token_secret: "",
};

const DECLARED_FIELD_READERS = {
  npm: (origin) => ({
    ...EMPTY_DECLARED_FIELDS,
    kind: "npm",
    package: origin.package || "",
    version: origin.version || "",
  }),
  github: (origin) => ({
    ...EMPTY_DECLARED_FIELDS,
    kind: "github",
    repo: origin.repo || "",
    version: origin.reference || "",
    token_secret: origin.token_secret || "",
  }),
};

/** 宣言済み MCP オリジン (`npm` / `github`) をフォーム初期値へ変換する。 */
export function declaredOriginFields(origin) {
  if (!origin || typeof origin !== "object") return { ...EMPTY_DECLARED_FIELDS };
  const reader = DECLARED_FIELD_READERS[origin.kind];
  return reader ? reader(origin) : { ...EMPTY_DECLARED_FIELDS };
}

const DECLARED_ORIGIN_BUILDERS = {
  npm: (fields) => buildOrigin("npm", {
    package: fields?.package,
    version: fields?.version,
  }),
  github: (fields) => {
    const spec = buildOrigin("github", {
      repo: fields?.repo,
      reference: fields?.version,
      token_secret: fields?.token_secret,
    });
    if (spec.error) return spec;
    if (spec.path) return { error: "Declared MCP origins cannot include a folder path." };
    return spec;
  },
};

/** 宣言済み MCP オリジン (`PUT /admin/mcp-origins/{name}`) の `origin` を検証・組み立てる。 */
export function buildDeclaredOrigin(kind, fields) {
  const builder = DECLARED_ORIGIN_BUILDERS[kind];
  if (!builder) return { error: "Declared origin must be npm or GitHub." };
  return builder(fields || {});
}
