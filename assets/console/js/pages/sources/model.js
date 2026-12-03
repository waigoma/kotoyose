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

function isValidSlug(name) {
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

/** Build the initial editable selection from a preview response. */
export function selectionFromPreview(preview) {
  return {
    skills: (preview?.skills || []).map((skill) => ({
      source_path: skill.source_path,
      name: skill.name,
      include: true,
    })),
    drafts: (preview?.mcp_drafts || []).map((draft) => ({
      name: draft.name,
      include: true,
    })),
  };
}

/** Return included skill names that still conflict (unchanged preview conflict, invalid slug, or duplicate). */
export function selectionConflicts(selection, preview) {
  const previewByPath = new Map((preview?.skills || []).map((skill) => [skill.source_path, skill]));
  const included = (selection?.skills || []).filter((skill) => skill.include);

  const counts = new Map();
  for (const item of included) {
    const name = trimText(item.name);
    if (name) counts.set(name, (counts.get(name) || 0) + 1);
  }

  const conflicts = new Set();
  for (const item of included) {
    const name = trimText(item.name);
    const orig = previewByPath.get(item.source_path);
    const unchangedPreviewConflict = Boolean(orig?.conflict) && name === orig.name;
    const duplicate = Boolean(name) && (counts.get(name) || 0) > 1;
    if (unchangedPreviewConflict || !isValidSlug(name) || duplicate) {
      conflicts.add(name || orig?.name || item.source_path || "");
    }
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
