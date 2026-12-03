// チャット入力欄の選択状態 (DOM 非依存モデル)。カタログを唯一のポリシー情報源として扱う。

export const SELECTION_MODE = Object.freeze({ COMPOSE: "compose", ALIAS: "alias" });

const ADHOC_PREFIX = "adhoc:";
const ADHOC_EMPTY_TOOLSET = "-";
const UNTAGGED_LABEL = "Untagged";
const COMPLETED_TURN_STATUSES = new Set(["completed", "done_unread"]);
const TAG_KIND_KEYS = new Set(["alias", "pool", "mcp", "prompt", "skill", "toolset"]);
const CHIP_DEFAULTS = Object.freeze({
  engine: "Choose engine", toolset: "No toolset", place: "Choose place",
  folder: "No folder", approval: "Default approval",
});

const str = (v) => (typeof v === "string" && v.trim() ? v.trim() : null);
const byName = (list, name) => (name && Array.isArray(list) ? list.find((x) => x.name === name) || null : null);
const defaultPreset = (catalog) => str(catalog?.default_preset);
const firstPlace = (catalog) => catalog?.places?.[0]?.name ?? null;
const matrixCell = (eng, place) => (eng && place && eng.places && typeof eng.places === "object" ? eng.places[place] || null : null);
const isResolvable = (eng, place) => Boolean(str(matrixCell(eng, place)?.connection));
const modeOf = (sel) => (sel?.mode === SELECTION_MODE.ALIAS ? SELECTION_MODE.ALIAS : SELECTION_MODE.COMPOSE);
const hasSaved = (catalog, name) => Boolean(byName(catalog?.aliases, name) || byName(catalog?.pools, name));

/** サーバー側 normalize_path と同じ字句規則で正規化する（UX 事前判定用、最終検証はサーバー側）。 */
function normalizeLexicalPath(raw) {
  if (typeof raw !== "string" || !raw.trim() || raw.includes("\0")) return null;
  const trimmed = raw.trim();
  const win = /^[A-Za-z]:[\\/]/.test(trimmed) || trimmed.startsWith("\\\\") || trimmed.startsWith("//");
  const s = win ? trimmed.replace(/\\/g, "/").toLowerCase() : trimmed;
  let prefix, rest;
  if (win && /^[a-z]:\//.test(s)) [prefix, rest] = [s.slice(0, 3), s.slice(3)];
  else if (win && s.startsWith("//")) {
    const [server, share, ...tail] = s.slice(2).split("/");
    if (!server || !share || server === "." || server === ".." || share === "." || share === "..") return null;
    [prefix, rest] = [`//${server}/${share}/`, tail.join("/")];
  } else if (s.startsWith("/")) [prefix, rest] = ["/", s.replace(/^\/+/, "")];
  else if (s === "~" || s.startsWith("~/")) [prefix, rest] = ["~/", s.startsWith("~/") ? s.slice(2) : ""];
  else return null;
  const parts = [];
  for (const part of rest.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!parts.length) return null;
      parts.pop();
    } else {
      if (win && (part.includes(":") || part.endsWith(".") || part.endsWith(" "))) return null;
      parts.push(part);
    }
  }
  return `${prefix}${parts.join("/")}`;
}

function isWithinRoots(path, roots) {
  const np = normalizeLexicalPath(path);
  return Boolean(np && roots.some((root) => {
    const nr = normalizeLexicalPath(root);
    return Boolean(nr && (np === nr || np.startsWith(nr.endsWith("/") ? nr : `${nr}/`)));
  }));
}

function isFolderKept(folder, placeObj) {
  if (!folder || !placeObj) return false;
  if (Array.isArray(placeObj.roots) && placeObj.roots.length > 0) return isWithinRoots(folder, placeObj.roots);
  const [a, b] = [normalizeLexicalPath(folder), normalizeLexicalPath(placeObj.cwd)];
  return Boolean(a && b && a === b);
}

const makeSelection = (f = {}) => ({
  mode: modeOf(f),
  alias: str(f.alias), engine: str(f.engine), toolset: str(f.toolset),
  place: str(f.place), folder: str(f.folder), effort: str(f.effort),
  approval: str(f.approval), project: str(f.project),
});

function buildCompose(catalog, f) {
  const eng = byName(catalog?.engines, str(f.engine));
  const ts = byName(catalog?.toolsets, str(f.toolset));
  return makeSelection({
    mode: SELECTION_MODE.COMPOSE, engine: f.engine, toolset: f.toolset,
    place: str(f.place) ?? firstPlace(catalog), folder: f.folder ?? f.cwd,
    effort: str(f.effort ?? f.reasoning_effort) ?? eng?.effort ?? null,
    approval: str(f.approval) ?? ts?.approval ?? defaultPreset(catalog), project: f.project,
  });
}

function buildAlias(catalog, f) {
  const aliasObj = byName(catalog?.aliases, str(f.alias));
  return makeSelection({
    mode: SELECTION_MODE.ALIAS, alias: f.alias,
    place: str(f.place) ?? aliasObj?.place ?? null, folder: f.folder ?? f.cwd,
    effort: f.effort ?? f.reasoning_effort,
    approval: str(f.approval) ?? aliasObj?.approval_preset ?? defaultPreset(catalog), project: f.project,
  });
}

function overlayFields(base, src, projectName) {
  if (!base || !src || typeof src !== "object") return base;
  const isCompose = base.mode === SELECTION_MODE.COMPOSE;
  return makeSelection({
    ...base,
    place: isCompose ? (str(src.place) ?? base.place) : base.place,
    toolset: isCompose ? (str(src.toolset) ?? base.toolset) : null,
    folder: str(src.cwd ?? src.folder) ?? base.folder,
    effort: str(src.reasoning_effort ?? src.effort) ?? base.effort,
    approval: str(src.approval) ?? base.approval,
    project: projectName,
  });
}

/** 完了済みターンから最後の model を返す。失敗・進行中・停止ターンは無視する。 */
export function lastCompletedTurnModel(turns) {
  if (!Array.isArray(turns)) return null;
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    const turn = turns[i];
    const status = typeof turn?.status === "string" ? turn.status.trim().toLowerCase() : "";
    if (COMPLETED_TURN_STATUSES.has(status) && str(turn?.model)) return str(turn.model);
  }
  return null;
}

/** カタログから engine (または alias) の利用可能な effort 段階を返す。 */
export function effortStepsFor(catalog, name) {
  const key = str(name);
  if (!key || !catalog) return [];
  const eng = byName(catalog.engines, key);
  if (eng) {
    if (Array.isArray(eng.efforts)) return eng.efforts.slice();
    const steps = eng.driver ? catalog.effort_steps?.[eng.driver] : null;
    return Array.isArray(steps) ? steps.slice() : [];
  }
  const aliasObj = byName(catalog.aliases, key);
  if (!aliasObj) return [];
  if (aliasObj.compose?.engine) return effortStepsFor(catalog, aliasObj.compose.engine);
  const steps = aliasObj.driver ? catalog.effort_steps?.[aliasObj.driver] : null;
  return Array.isArray(steps) ? steps.slice() : [];
}

function fromPreferred(catalog, preferred, projectName) {
  if (!preferred) return null;
  if (typeof preferred === "string") {
    const name = str(preferred);
    if (!name) return null;
    if (hasSaved(catalog, name)) return buildAlias(catalog, { alias: name, project: projectName });
    const eng = byName(catalog?.engines, name);
    if (!eng) return null;
    const place = (catalog?.places ?? []).find((p) => isResolvable(eng, p.name))?.name ?? firstPlace(catalog);
    return buildCompose(catalog, { engine: eng.name, place, project: projectName });
  }
  if (typeof preferred !== "object") return null;
  if (preferred.mode === SELECTION_MODE.ALIAS || str(preferred.alias)) {
    const alias = str(preferred.alias);
    if (!alias || !hasSaved(catalog, alias)) return null;
    return buildAlias(catalog, { ...preferred, alias, project: str(preferred.project) ?? projectName });
  }
  const eng = byName(catalog?.engines, str(preferred.engine));
  if (!eng) return null;
  const ts = byName(catalog?.toolsets, str(preferred.toolset));
  return buildCompose(catalog, { ...preferred, engine: eng.name, toolset: ts ? ts.name : null, project: str(preferred.project) ?? projectName });
}

function fallbackSelection(catalog, project) {
  const place = str(project?.place) ?? firstPlace(catalog);
  const engines = Array.isArray(catalog?.engines) ? catalog.engines : [];
  const places = Array.isArray(catalog?.places) ? catalog.places : [];
  const common = { folder: project?.folder ?? null, approval: project?.approval ?? null, project: str(project?.name) };
  if (engines.length > 0 && places.length > 0) {
    const resolvable = place ? engines.find((e) => isResolvable(e, place)) || null : null;
    return buildCompose(catalog, { ...common, engine: resolvable?.name ?? null, toolset: project?.toolset ?? null, place });
  }
  const firstSaved = catalog?.aliases?.[0]?.name ?? catalog?.pools?.[0]?.name ?? null;
  return firstSaved ? buildAlias(catalog, { ...common, alias: firstSaved }) : buildCompose(catalog, { ...common, engine: null, place });
}

/**
 * 初期選択を決定する。
 * 優先順位: sessionSettings → project 既定値 → 最後の完了ターン model (alias) → preferred → 最初の place で解決可能な最初の engine。
 */
export function initialSelection({ catalog, sessionSettings = null, project = null, lastCompletedModel = undefined, turns = null, preferred = null } = {}) {
  const projectName = str(sessionSettings?.project) ?? str(project?.name);
  if (str(sessionSettings?.alias)) return buildAlias(catalog, { ...sessionSettings, project: projectName });
  if (str(sessionSettings?.engine)) {
    return buildCompose(catalog, { ...sessionSettings, place: str(sessionSettings.place) ?? str(project?.place), project: projectName });
  }

  let base = str(project?.engine) ? buildCompose(catalog, { ...project, project: projectName }) : null;
  if (!base) {
    const completed = str(lastCompletedModel !== undefined ? lastCompletedModel : lastCompletedTurnModel(turns));
    if (completed && hasSaved(catalog, completed)) {
      base = buildAlias(catalog, { alias: completed, folder: project?.folder ?? null, approval: project?.approval ?? null, project: projectName });
    }
  }
  if (!base) base = overlayFields(fromPreferred(catalog, preferred, projectName), project, projectName);
  if (!base) base = fallbackSelection(catalog, project);
  return overlayFields(base, sessionSettings, projectName);
}

export function chooseEngine(sel, catalog, engineName) {
  const name = str(engineName);
  const eng = byName(catalog?.engines, name);
  const steps = effortStepsFor(catalog, name);
  const engDefault = eng?.effort && steps.includes(eng.effort) ? eng.effort : null;
  const kept = str(sel?.effort) && steps.includes(str(sel?.effort)) ? str(sel?.effort) : null;
  const nextEffort = sel?.engine === name ? (kept ?? engDefault) : (engDefault ?? kept);
  const nextPlace = str(sel?.place) ?? (eng ? ((catalog?.places ?? []).find((p) => isResolvable(eng, p.name))?.name ?? firstPlace(catalog)) : null);
  return makeSelection({ ...sel, mode: SELECTION_MODE.COMPOSE, alias: null, engine: name, place: nextPlace, effort: nextEffort, approval: str(sel?.approval) ?? defaultPreset(catalog) });
}

export const chooseEffort = (sel, _catalog, effort) => makeSelection({ ...sel, effort: str(effort) });
export const chooseFolder = (sel, _catalog, folder) => makeSelection({ ...sel, folder: str(folder) });
export const chooseApproval = (sel, _catalog, approval) => makeSelection({ ...sel, approval: str(approval) });

export function chooseToolset(sel, catalog, toolsetName) {
  const name = str(toolsetName);
  const ts = byName(catalog?.toolsets, name);
  return makeSelection({ ...sel, toolset: name, approval: str(sel?.approval) ?? ts?.approval ?? defaultPreset(catalog) });
}

export function choosePlace(sel, catalog, placeName) {
  const nextPlace = str(placeName);
  const prevFolder = str(sel?.folder);
  const nextFolder = isFolderKept(prevFolder, byName(catalog?.places, nextPlace)) ? prevFolder : null;
  let [nextEngine, nextEffort] = [str(sel?.engine), str(sel?.effort)];
  if (sel?.mode !== SELECTION_MODE.ALIAS && nextEngine) {
    const eng = byName(catalog?.engines, nextEngine);
    if (!eng || !isResolvable(eng, nextPlace)) [nextEngine, nextEffort] = [null, null];
  }
  return makeSelection({ ...sel, place: nextPlace, folder: nextFolder, engine: nextEngine, effort: nextEffort });
}

export function chooseAlias(sel, catalog, aliasName) {
  const name = str(aliasName);
  const aliasObj = byName(catalog?.aliases, name);
  const nextPlace = aliasObj?.place ?? null;
  const prevFolder = str(sel?.folder);
  const nextFolder = nextPlace ? (isFolderKept(prevFolder, byName(catalog?.places, nextPlace)) ? prevFolder : null) : prevFolder;
  const prevEffort = str(sel?.effort);
  return makeSelection({
    ...sel, mode: SELECTION_MODE.ALIAS, alias: name, engine: null, toolset: null, place: nextPlace, folder: nextFolder,
    effort: prevEffort && effortStepsFor(catalog, name).includes(prevEffort) ? prevEffort : null,
    approval: aliasObj?.approval_preset ?? str(sel?.approval) ?? defaultPreset(catalog),
  });
}

/** provider ごとに engine 一覧をまとめ、指定 place での解決可否とサーバー理由文字列 (B20) を付与する。 */
export function engineGroups(catalog, place) {
  const placeName = str(place);
  const groups = new Map();
  for (const eng of Array.isArray(catalog?.engines) ? catalog.engines : []) {
    const provider = str(eng.provider) || "other";
    if (!groups.has(provider)) groups.set(provider, { provider, engines: [] });
    const cell = placeName ? matrixCell(eng, placeName) : null;
    const disabled = Boolean(placeName) && !str(cell?.connection);
    groups.get(provider).engines.push({ name: eng.name, label: str(eng.label) || eng.name, disabled, reason: disabled ? str(cell?.error) : null });
  }
  return Array.from(groups.values());
}

/** 保存済み alias / pool をタグ単位でグループ化する。未タグは最後に "Untagged" としてまとめる。 */
export function savedGroups(catalog, tags = null) {
  const structured = tags && typeof tags === "object" && Object.keys(tags).some((k) => TAG_KIND_KEYS.has(k) && tags[k] && typeof tags[k] === "object" && !Array.isArray(tags[k]));
  const aliasTags = structured ? (tags.alias || {}) : (tags && typeof tags === "object" ? tags : {});
  const poolTags = structured ? (tags.pool || {}) : (tags && typeof tags === "object" ? tags : {});
  const entries = [
    ...(Array.isArray(catalog?.aliases) ? catalog.aliases.map((a) => ({ name: a.name, kind: "alias", tags: aliasTags[a.name] })) : []),
    ...(Array.isArray(catalog?.pools) ? catalog.pools.map((p) => ({ name: p.name, kind: "pool", tags: poolTags[p.name] })) : []),
  ];
  const byTag = new Map();
  const untagged = [];
  for (const entry of entries) {
    const seen = new Set();
    const unique = (Array.isArray(entry.tags) ? entry.tags.map(str).filter(Boolean) : []).filter((t) => {
      const k = t.toLowerCase();
      if (seen.has(k)) return false;
      seen.add(k);
      return true;
    });
    const item = { name: entry.name, kind: entry.kind };
    if (!unique.length) untagged.push(item);
    else for (const tag of unique) {
      if (!byTag.has(tag)) byTag.set(tag, []);
      byTag.get(tag).push(item);
    }
  }
  const out = Array.from(byTag.entries()).sort(([a], [b]) => a.localeCompare(b, "en", { sensitivity: "base" })).map(([tag, items]) => ({ tag, items }));
  if (untagged.length) out.push({ tag: UNTAGGED_LABEL, items: untagged });
  return out;
}

const VALIDATORS = {
  [SELECTION_MODE.COMPOSE](sel, catalog) {
    const reasons = [];
    const [engineName, placeName, toolsetName, folder, effort] = [str(sel.engine), str(sel.place), str(sel.toolset), str(sel.folder), str(sel.effort)];
    const [eng, placeObj] = [byName(catalog?.engines, engineName), byName(catalog?.places, placeName)];
    if (!engineName) reasons.push("Choose an engine");
    else if (!eng) reasons.push(`Unknown engine '${engineName}'`);
    if (!placeName) reasons.push("Choose a place");
    else if (!placeObj) reasons.push(`Unknown place '${placeName}'`);
    else if (eng) {
      const cell = matrixCell(eng, placeName);
      if (str(cell?.error)) reasons.push(cell.error);
      else if (!str(cell?.connection)) reasons.push(`Engine '${engineName}' is unavailable on place '${placeName}'`);
    }
    if (toolsetName && !byName(catalog?.toolsets, toolsetName)) reasons.push(`Unknown toolset '${toolsetName}'`);
    if (folder && placeObj?.roots?.length && !isWithinRoots(folder, placeObj.roots)) reasons.push(`Folder is outside the roots of ${placeName}`);
    if (effort && eng && !effortStepsFor(catalog, engineName).includes(effort)) reasons.push(`${engineName} does not offer effort ${effort}`);
    return reasons;
  },
  [SELECTION_MODE.ALIAS](sel, catalog) {
    const reasons = [];
    const [aliasName, folder, effort] = [str(sel.alias), str(sel.folder), str(sel.effort)];
    if (!aliasName) return ["Choose an engine"];
    const aliasObj = byName(catalog?.aliases, aliasName);
    if (!aliasObj && !byName(catalog?.pools, aliasName)) return [`Unknown alias '${aliasName}'`];
    const placeObj = byName(catalog?.places, aliasObj?.place ?? null);
    if (folder && placeObj?.roots?.length && !isWithinRoots(folder, placeObj.roots)) reasons.push(`Folder is outside the roots of ${aliasObj.place}`);
    if (effort && aliasObj && !effortStepsFor(catalog, aliasName).includes(effort)) reasons.push(`${aliasName} does not offer effort ${effort}`);
    return reasons;
  },
};

/** 選択状態を検証し、送信をブロックすべき理由一覧を返す。空配列なら送信可能。 */
export function validateSelection(sel, catalog) {
  if (!sel || typeof sel !== "object") return ["Choose an engine"];
  return (VALIDATORS[sel.mode] || VALIDATORS[SELECTION_MODE.COMPOSE])(sel, catalog);
}

const REQUEST_BUILDERS = {
  [SELECTION_MODE.COMPOSE](sel) {
    const [engine, toolset, place] = [str(sel.engine), str(sel.toolset), str(sel.place)];
    return {
      // B14: resolve.rs::adhoc_alias_name と同一形式
      model: engine && place ? `${ADHOC_PREFIX}${engine}/${toolset || ADHOC_EMPTY_TOOLSET}/${place}` : "",
      selection: { engine, toolset, place, approval: str(sel.approval), project: str(sel.project) },
      cwd: str(sel.folder), reasoning_effort: str(sel.effort),
    };
  },
  [SELECTION_MODE.ALIAS]: (sel) => ({
    model: str(sel.alias) || "",
    selection: { approval: str(sel.approval), project: str(sel.project) },
    cwd: str(sel.folder), reasoning_effort: str(sel.effort),
  }),
};

export const requestFields = (sel) => REQUEST_BUILDERS[modeOf(sel)](sel || {});

const approvalLabel = (catalog, presetId) => {
  const id = str(presetId) ?? defaultPreset(catalog);
  return id ? (str((catalog?.presets ?? []).find((p) => p.id === id)?.label) || id) : CHIP_DEFAULTS.approval;
};

const CHIP_BUILDERS = {
  [SELECTION_MODE.COMPOSE](sel, catalog) {
    const eng = byName(catalog?.engines, str(sel.engine));
    const base = str(eng?.label) || str(sel.engine) || CHIP_DEFAULTS.engine;
    const place = str(sel.place);
    return {
      engine: str(sel.engine) && str(sel.effort) ? `${base} · ${str(sel.effort)}` : base,
      toolset: str(sel.toolset) || CHIP_DEFAULTS.toolset,
      place: place || CHIP_DEFAULTS.place,
      folder: str(sel.folder) || str(byName(catalog?.places, place)?.cwd) || CHIP_DEFAULTS.folder,
      approval: approvalLabel(catalog, sel.approval),
    };
  },
  [SELECTION_MODE.ALIAS](sel, catalog) {
    const aliasName = str(sel.alias);
    const aliasObj = byName(catalog?.aliases, aliasName);
    const base = aliasName || CHIP_DEFAULTS.engine;
    const place = str(sel.place) ?? str(aliasObj?.place);
    return {
      engine: aliasName && str(sel.effort) ? `${base} · ${str(sel.effort)}` : base,
      toolset: str(aliasObj?.compose?.toolset) || CHIP_DEFAULTS.toolset,
      place: place || str(aliasObj?.placement) || CHIP_DEFAULTS.place,
      folder: str(sel.folder) || str(byName(catalog?.places, place)?.cwd) || CHIP_DEFAULTS.folder,
      approval: approvalLabel(catalog, sel.approval ?? aliasObj?.approval_preset),
    };
  },
};

export const chipLabels = (sel, catalog) => CHIP_BUILDERS[modeOf(sel)](sel || {}, catalog);

const PATCH_BUILDERS = {
  [SELECTION_MODE.COMPOSE]: (sel) => ({
    alias: null, engine: str(sel.engine), toolset: str(sel.toolset), place: str(sel.place),
    cwd: str(sel.folder), reasoning_effort: str(sel.effort), approval: str(sel.approval), project: str(sel.project),
  }),
  [SELECTION_MODE.ALIAS]: (sel) => ({
    alias: str(sel.alias), engine: null, toolset: null, place: str(sel.place),
    cwd: str(sel.folder), reasoning_effort: str(sel.effort), approval: str(sel.approval), project: str(sel.project),
  }),
};

/** `PUT /admin/sessions/settings` に渡す merge-patch 本体を返す（conversation_key は呼び出し側で付与する）。 */
export const settingsPatch = (sel) => PATCH_BUILDERS[modeOf(sel)](sel || {});
