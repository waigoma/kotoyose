import { dot } from "./badge.js";
import { el } from "../core/dom.js";
import { resetLabel, tightestWindowIndex } from "../core/format.js";

function quotaResetInfo(win) {
  if (win && win.resets_at) {
    const targetMs = new Date(win.resets_at).getTime();
    const abs = Number.isFinite(targetMs)
      ? new Date(targetMs).toLocaleString([], {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          hour12: false,
        })
      : String(win.resets_at);
    const rel = resetLabel(win.resets_at);
    const text = /^\d+[dhm]/.test(rel) ? `in ${rel}` : rel;
    return { text, title: abs };
  }
  if (win && win.resets_text) {
    return { text: win.resets_text, title: win.resets_text };
  }
  return { text: "", title: null };
}

const AGY_BUCKET_LABELS = {
  "gemini-weekly": "Gemini · Weekly",
  "gemini-5h": "Gemini · Session (5h)",
  "3p-weekly": "Claude & GPT · Weekly",
  "3p-5h": "Claude & GPT · Session (5h)",
  "gemini-argon-wtu-weekly": "Argon · Weekly",
  "gemini-argon-wtu-5h": "Argon · Session (5h)",
};
const AGY_GROUP_ALIASES = {
  "gemini models": "Gemini",
  "claude and gpt models": "Claude & GPT",
  "gemini 4 argon": "Argon",
};

/**
 * Provider ごとに違う窓の名前を同じ言い方にそろえる (表示だけ。title には元の名前を残す)。
 * Claude CLI: "Current session" / "Current week (all models)" / "Current week (Fable)"
 * Codex:      "5h" / "7d"
 * Antigravity: "Gemini · Weekly" / "Gemini · Session (5h)" / "Claude & GPT · Weekly" / "Argon · Weekly"
 */
export function quotaDisplayLabel(raw) {
  const label = String(raw || "").trim();
  const lower = label.toLowerCase();
  if (lower === "current session" || lower === "5h" || lower === "primary") return "Session (5h)";
  if (lower === "7d" || lower === "secondary" || lower === "current week (all models)") return "Weekly (7d)";
  const week = /^current week \((.+)\)$/i.exec(label);
  if (week) return `Weekly · ${week[1]}`;
  if (AGY_BUCKET_LABELS[lower]) return AGY_BUCKET_LABELS[lower];
  const groupWin = /^(.+?)\s*[·•]\s*(.+)$/.exec(label);
  if (groupWin) {
    const rawGroup = groupWin[1].trim();
    const group = AGY_GROUP_ALIASES[rawGroup.toLowerCase()] || rawGroup;
    const rawWin = groupWin[2].trim();
    const winLower = rawWin.toLowerCase();
    const win = (winLower === "weekly" || winLower === "7d" || winLower === "seven_day")
      ? "Weekly"
      : (winLower === "5h" || winLower === "five_hour" || winLower === "session" || winLower === "session (5h)")
        ? "Session (5h)"
        : rawWin;
    return `${group} · ${win}`;
  }
  return label || "Quota";
}

export function renderQuotaRows(quota, { via = null } = {}) {
  const list = Array.isArray(quota) ? quota : [];
  if (list.length === 0) return null;
  return el("div", { class: "quota-rows" },
    via ? el("div", { class: "quota-via hint mono" }, `via ${via}`) : null,
    list.map((win) => {
      const pct = Math.max(0, Math.min(100, Math.round(Number(win.used_percent) || 0)));
      const dotTone = pct >= 90 ? "negative" : pct >= 70 ? "warning" : "positive";
      const fillTone = pct >= 90 ? "danger" : pct >= 70 ? "warning" : "ok";
      const raw = win.label || win.window || "quota";
      const label = quotaDisplayLabel(raw);
      const reset = quotaResetInfo(win);
      return el("div", { class: "quota-win" },
        dot(dotTone),
        el("span", { class: "quota-label", title: raw }, label),
        el("div", { class: "quota-track" },
          el("div", { class: `quota-fill ${fillTone}`, style: `width: ${pct}%` })),
        el("span", { class: "quota-pct mono" }, `${pct}% used`),
        el("span", { class: "quota-reset mono", title: reset.title }, reset.text));
    }));
}

export function quotaSignature(quota) {
  const list = Array.isArray(quota) ? quota : [];
  if (list.length === 0) return "";
  return JSON.stringify(list.map((win) => ({
    label: String((win && (win.label || win.window)) || ""),
    used_percent: (win && win.used_percent !== undefined) ? win.used_percent : null,
    resets_at: (win && win.resets_at !== undefined) ? win.resets_at : null,
    resets_text: (win && win.resets_text !== undefined) ? win.resets_text : null,
  })));
}

export function renderCompactQuota(quota, { kind = "via", sourceId, via = null, open = false, onToggle = () => {} } = {}) {
  const list = Array.isArray(quota) ? quota : [];
  if (list.length === 0 || !sourceId) return null;
  const idx = tightestWindowIndex(list);
  const tightest = idx >= 0 ? list[idx] : list[0];
  const pct = Math.max(0, Math.min(100, Math.round(Number(tightest && tightest.used_percent) || 0)));
  const tone = pct >= 90 ? "negative" : pct >= 70 ? "warning" : "positive";
  const reset = quotaResetInfo(tightest);
  const prefix = kind === "same" ? `Same quota as ${sourceId}` : `Quota via ${sourceId}`;
  const resetPart = reset.text ? ` · resets ${reset.text}` : "";
  const text = `${prefix} · tightest ${pct}%${resetPart}`;

  let expanded = false;
  let rowsNode = null;
  const toggleBtn = el("button", {
    type: "button",
    class: `quota-compact is-${tone}`,
    "aria-expanded": "false",
    title: reset.title ? `${text} (${reset.title})` : text,
  },
  dot(tone),
  el("span", { class: "quota-compact-text" }, text));

  const wrap = el("div", { class: "quota-compact-wrap" }, toggleBtn);

  const setExpanded = (value) => {
    expanded = value;
    toggleBtn.setAttribute("aria-expanded", expanded ? "true" : "false");
    wrap.classList.toggle("is-expanded", expanded);
    if (expanded) {
      if (!rowsNode) {
        rowsNode = renderQuotaRows(list, { via });
      }
      if (rowsNode) wrap.append(rowsNode);
    } else if (rowsNode && rowsNode.parentNode) {
      rowsNode.parentNode.removeChild(rowsNode);
    }
  };

  toggleBtn.addEventListener("click", (event) => {
    event.preventDefault();
    event.stopPropagation();
    setExpanded(!expanded);
    onToggle(expanded);
  });
  if (open) setExpanded(true);

  return wrap;
}
