// 委譲通知ブロック (<agent-notification>) の除去と、会話タイムライン用区切り行の表示モデル (DOM 非依存)。

import { wakeNotice } from "./agents-model.js";

const NOTICE_BLOCK_RE = /<agent-notification>[\s\S]*?<\/agent-notification>/g;
const NOTICE_BLOCK_CAPTURE_RE = /<agent-notification>([\s\S]*?)<\/agent-notification>/g;

function readTag(block, tag) {
  const match = new RegExp(`<${tag}>([\\s\\S]*?)<\\/${tag}>`).exec(block);
  return match ? match[1].trim() : null;
}

/**
 * ユーザー発言に前置された `<agent-notification>…</agent-notification>` ブロックをすべて除き、
 * 残った本文前後の空行を詰める。
 */
export function stripNotices(text) {
  if (typeof text !== "string" || !text) return "";
  if (!text.includes("<agent-notification>")) return text;
  const stripped = text
    .replace(NOTICE_BLOCK_RE, "")
    .replace(/(?:\r?\n){3,}/g, "\n\n")
    .replace(/^(?:[ \t]*\r?\n)+/, "")
    .replace(/(?:\r?\n[ \t]*)+$/, "");
  return stripped.trim() === "" ? "" : stripped;
}

function parseNoticeBlocks(text) {
  if (typeof text !== "string" || !text.includes("<agent-notification>")) return [];
  const list = [];
  for (const match of text.matchAll(NOTICE_BLOCK_CAPTURE_RE)) {
    const block = match[1];
    list.push({
      task_id: readTag(block, "task-id"),
      agent: readTag(block, "agent"),
      status: readTag(block, "status") || "completed",
    });
  }
  return list;
}

function noticeLabel(notice) {
  if (typeof notice?.agent === "string" && notice.agent.trim()) return notice.agent.trim();
  if (typeof notice?.task_id === "string" && notice.task_id.trim()) return notice.task_id.trim();
  return "agent";
}

function normalizeStatus(status) {
  const raw = typeof status === "string" ? status.trim().toLowerCase() : "";
  if (raw === "failed" || raw === "error") return "failed";
  if (raw === "cancelled" || raw === "canceled") return "cancelled";
  return "completed";
}

function toneForStatus(status) {
  if (status === "failed") return "negative";
  if (status === "completed") return "positive";
  return "neutral";
}

/** ターンまたはライブ記録から、通知・自動再開を示す区切り行の表示モデルを組み立てる。 */
export function noticeDividerModel(source) {
  if (!source || typeof source !== "object") return null;
  const origin = source.turnOrigin ?? source.turn_origin ?? source.metadata?.turn_origin ?? null;
  const rawNotices = source.wakeNotices ?? source.wake_notices ?? source.metadata?.wake_notices ?? null;
  const notices = Array.isArray(rawNotices) && rawNotices.length > 0
    ? rawNotices
    : parseNoticeBlocks(source.prompt);
  const wake = origin === "wake";
  if (!wake && notices.length === 0) return null;

  if (wake) {
    if (notices.length === 0) {
      return { text: "Auto-resumed", wake: true, count: 0, tone: "neutral" };
    }
    if (notices.length === 1) {
      const status = normalizeStatus(notices[0]?.status);
      return {
        text: `${noticeLabel(notices[0])} ${status} (auto-resumed)`,
        wake: true,
        count: 1,
        tone: toneForStatus(status),
      };
    }
    const statuses = new Set(notices.map((n) => normalizeStatus(n?.status)));
    const groupStatus = statuses.size === 1 ? [...statuses][0] : "finished";
    return {
      text: `${notices.length} agents ${groupStatus} (auto-resumed)`,
      wake: true,
      count: notices.length,
      tone: statuses.size === 1 ? toneForStatus(groupStatus) : "neutral",
    };
  }

  if (notices.length === 1) {
    return {
      text: `Sent with result from ${noticeLabel(notices[0])}`,
      wake: false,
      count: 1,
      tone: "neutral",
    };
  }
  return {
    text: `Sent with results from ${notices.length} agents`,
    wake: false,
    count: notices.length,
    tone: "neutral",
  };
}

/** 連続上限到達や起動エラーで自動再開できなかったときの一時末尾行モデルを返す。 */
export function wakeStatusDividerModel(detail) {
  const text = wakeNotice(detail);
  if (!text) return null;
  const isError = Boolean(typeof detail?.wake_error === "string" && detail.wake_error.trim());
  return { text, isError };
}
