// チャットサイドバーのプロジェクト別グルーピングと新規チャット初期選択の DOM 非依存モデル。

const NO_PROJECT_TITLE = "No project";

const str = (v) => (typeof v === "string" && v.trim() ? v.trim() : null);

const compareText = (a, b) => a.localeCompare(b, "en", { sensitivity: "base" }) || a.localeCompare(b);

function sessionTimestamp(session) {
  const raw = session?.last_seen_at ?? session?.updated_at ?? session?.created_at ?? null;
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : -Infinity;
  if (typeof raw === "string" && raw.trim()) {
    const parsed = Date.parse(raw);
    return Number.isFinite(parsed) ? parsed : -Infinity;
  }
  return -Infinity;
}

function projectSubtitle(project) {
  const parts = [str(project?.place), str(project?.folder)].filter(Boolean);
  return parts.length ? parts.join(" · ") : null;
}

const projectPosition = (project) => (
  typeof project?.position === "number" && Number.isFinite(project.position)
    ? project.position
    : Number.MAX_SAFE_INTEGER
);

/**
 * セッション一覧をプロジェクト単位にまとめる。
 * ピン留めは position 昇順、その他は最新セッション時刻の降順で、末尾に "No project" を置く。
 */
export function groupSessions(sessions = [], projects = []) {
  const projectList = Array.isArray(projects) ? projects.filter((p) => p && str(p.name)) : [];
  const buckets = new Map();
  for (const project of projectList) {
    buckets.set(project.name, { project, sessions: [], latest: -Infinity });
  }

  const unassigned = [];
  for (const session of Array.isArray(sessions) ? sessions : []) {
    if (!session) continue;
    const projectName = str(session.project);
    const bucket = projectName ? buckets.get(projectName) : null;
    if (!bucket) {
      unassigned.push(session);
      continue;
    }
    bucket.sessions.push(session);
    const ts = sessionTimestamp(session);
    if (ts > bucket.latest) bucket.latest = ts;
  }

  const pinned = [];
  const others = [];
  for (const bucket of buckets.values()) {
    (bucket.project.pinned ? pinned : others).push(bucket);
  }

  pinned.sort((a, b) => (
    projectPosition(a.project) - projectPosition(b.project)
    || compareText(a.project.name, b.project.name)
  ));
  others.sort((a, b) => (
    (b.latest === a.latest ? 0 : (b.latest > a.latest ? 1 : -1))
    || compareText(a.project.name, b.project.name)
  ));

  const toGroup = ({ project, sessions: list }) => ({
    project,
    title: str(project.label) || project.name,
    subtitle: projectSubtitle(project),
    sessions: list,
  });
  const unpinned = others.map(toGroup);

  if (unassigned.length > 0) {
    unpinned.push({ project: null, title: NO_PROJECT_TITLE, subtitle: null, sessions: unassigned });
  }
  return { pinned: pinned.map(toGroup), unpinned };
}

/** プロジェクトの既定値から新規チャット用の Partial<Selection> を組み立てる。 */
export function projectSelection(project) {
  if (!project || typeof project !== "object") return {};
  const selection = {};
  const projectName = str(project.name);
  if (projectName) selection.project = projectName;
  const place = str(project.place);
  if (place) selection.place = place;
  const folder = str(project.folder);
  if (folder) selection.folder = folder;
  const model = str(project.model);
  if (model) {
    selection.mode = "compose";
    selection.alias = null;
    selection.model = model;
    selection.effort = str(project.effort) || null;
  }
  const toolset = str(project.toolset);
  if (toolset) selection.toolset = toolset;
  const approval = str(project.approval);
  if (approval) selection.approval = approval;
  return selection;
}

export function pinnedPositionChanges(pinned, index, direction) {
  const project = pinned[index];
  const neighbor = pinned[index + direction];
  if (!project || !neighbor) return [];

  const position = (neighbor.position ?? 0) + direction;
  const changes = [];
  let next = position + direction;
  for (let i = index + 2 * direction; pinned[i]; i += direction) {
    const current = pinned[i].position ?? 0;
    if (direction * current >= direction * next) break;
    changes.push({ project: pinned[i], position: next });
    next += direction;
  }
  return [...changes.reverse(), { project, position }];
}
