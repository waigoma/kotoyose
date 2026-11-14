// Display helpers. Times are shown in the browser's local zone, as "MM/DD HH:MM".

const pad = (n) => String(n).padStart(2, "0");

export function timeLabel(iso) {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return String(iso);
  return `${pad(date.getMonth() + 1)}/${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function count(value) {
  return value === null || value === undefined ? "—" : Number(value).toLocaleString("en-US");
}

/** The sanction of a route, as the console shows it. */
export const SANCTION = {
  official: { label: "Official", tone: "positive" },
  acknowledged: { label: "Acknowledged", tone: "ring-positive" },
  needs_ack: { label: "Needs acknowledgement", tone: "ring-warning" },
};

export function sanctionOf(status) {
  return SANCTION[status] || { label: status || "Unknown", tone: "" };
}

/** Candidate states in a pool view that still block a call. */
export const BLOCKED_STATES = new Set(["limited", "auth_expired"]);
