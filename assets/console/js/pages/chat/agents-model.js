// 右パネル (Agents) と同期判定で使う純粋な表示モデル (DOM 非依存)。

const TOOL_STATUS_LABELS = Object.freeze({
  in_progress: "running",
  succeeded: "completed",
  stopped: "stopped",
});

function parseTimestamp(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value !== "string" || !value) return null;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}

function formatElapsed(startedAt, endedAt, status, now) {
  const startMs = parseTimestamp(startedAt);
  if (startMs === null) return "—";
  const endMs = status === "running"
    ? now
    : (parseTimestamp(endedAt) ?? now);
  const diffSec = Math.max(0, Math.floor((endMs - startMs) / 1000));
  if (diffSec < 60) return `${diffSec}s`;
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? `${hrs}h ${remMins}m` : `${hrs}h`;
}

function formatTool(tool, status) {
  if (status !== "running" || !tool) return null;
  if (typeof tool === "string") return tool || null;
  if (typeof tool !== "object") return null;
  const title = typeof tool.title === "string" && tool.title.trim()
    ? tool.title.trim()
    : (typeof tool.name === "string" ? tool.name.trim() : "");
  const rawStatus = typeof tool.status === "string" ? tool.status.trim() : "";
  const statusLabel = TOOL_STATUS_LABELS[rawStatus] || rawStatus;
  if (title && statusLabel) return `${title} — ${statusLabel}`;
  return title || null;
}

function formatLabel(row) {
  if (typeof row?.label === "string" && row.label.trim()) return row.label.trim();
  const compose = row?.compose;
  if (compose && typeof compose === "object") {
    const parts = [compose.model, compose.toolset].filter((v) => typeof v === "string" && v.trim());
    if (parts.length) return parts.join(" · ");
  }
  return row?.task_id || "Agent";
}

function normalizeState(status, approvals) {
  const raw = typeof status === "string" ? status.toLowerCase() : "running";
  if ((raw === "running" || !raw) && approvals.length > 0) return "approval";
  if (raw === "cancelled" || raw === "canceled") return "cancelled";
  if (raw === "completed" || raw === "failed" || raw === "running") return raw;
  return "running";
}

function approvalCount(value) {
  if (typeof value === "number") return Number.isFinite(value) ? Math.max(0, value) : 0;
  if (value && typeof value.approvals === "number") return Math.max(0, value.approvals);
  if (Array.isArray(value?.agents)) {
    let total = 0;
    for (const agent of value.agents) {
      if (!agent?.delivered && Array.isArray(agent?.approvals)) {
        total += agent.approvals.length;
      }
    }
    return total;
  }
  return 0;
}

function hasId(setOrArray, id) {
  if (!id || !setOrArray) return false;
  if (typeof setOrArray.has === "function") return setOrArray.has(id);
  if (Array.isArray(setOrArray)) return setOrArray.includes(id);
  return false;
}

/** 未配送の子エージェント一覧をパネル表示用の行データに整形する。 */
export function agentRows(payload, now = Date.now()) {
  const agents = Array.isArray(payload?.agents) ? payload.agents : [];
  const rows = [];
  for (const row of agents) {
    if (!row || row.delivered === true) continue;
    const rawStatus = typeof row.status === "string" ? row.status.toLowerCase() : "running";
    const approvals = Array.isArray(row.approvals) ? row.approvals : [];
    const state = normalizeState(rawStatus, approvals);
    const canStop = state === "running" || state === "approval";
    rows.push({
      taskId: row.task_id ?? null,
      conversationId: row.conversation_id ?? null,
      label: formatLabel(row),
      elapsed: formatElapsed(row.started_at, row.ended_at, rawStatus, now),
      state,
      tool: formatTool(row.tool, rawStatus),
      approvals,
      canStop,
      errorText: typeof row.error === "string" && row.error ? row.error : null,
    });
  }
  return rows;
}

/** ヘッダーボタンやサイドバーに出す実行中人数と強調トーンを返す。 */
export function panelBadge(summaryEntry) {
  const count = Math.max(0, Number(summaryEntry?.running) || 0);
  const approvals = Math.max(0, Number(summaryEntry?.approvals) || 0);
  return {
    count,
    tone: approvals > 0 ? "attention" : "neutral",
  };
}

/** 承認待ちが 0 件から 1 件以上に増えたときだけ自動でパネルを開く。 */
export function shouldAutoOpen(prev, next) {
  return approvalCount(prev) === 0 && approvalCount(next) > 0;
}

/** ポーリング結果から turnStore 同期 / 履歴再読込 / 何もしない のいずれかを決める。 */
export function wakeAction(summaryEntry, knownTurnIds, liveTurnIds) {
  if (!summaryEntry || typeof summaryEntry !== "object") return "noop";
  const parentTurnId = summaryEntry.parent_turn_id || null;
  if (parentTurnId && !hasId(liveTurnIds, parentTurnId)) {
    return "sync";
  }
  const wakeTurnId = summaryEntry.last_wake?.turn_id || null;
  if (wakeTurnId && wakeTurnId !== parentTurnId) {
    if (!hasId(liveTurnIds, wakeTurnId) && !hasId(knownTurnIds, wakeTurnId)) {
      return "reload";
    }
  }
  return "noop";
}

/** 自動起動が止まった理由、または起動失敗のエラー文言を返す。 */
export function wakeNotice(entry) {
  if (!entry || typeof entry !== "object") return null;
  if (typeof entry.wake_error === "string" && entry.wake_error.trim()) {
    return `Could not resume automatically: ${entry.wake_error.trim()}`;
  }
  if (entry.chain?.stopped) {
    const limit = entry.chain?.limit;
    if (typeof limit === "number" && Number.isFinite(limit) && limit > 0) {
      return `Auto-wake paused after ${limit} consecutive turns. Reply to continue.`;
    }
    return "Auto-wake paused. Reply to continue.";
  }
  return null;
}
