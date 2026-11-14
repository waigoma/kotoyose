// Dashboard: what needs attention, and the latest requests. Uses only the existing admin reads.

import { api } from "../api.js";
import { dot, el, errorLine } from "../dom.js";
import { LEGACY_HREF, setNavCount } from "../nav.js";
import { BLOCKED_STATES, authLabel, authTone, count, timeLabel } from "../format.js";
import { connectionHash, renderQuotaRows } from "./providers.js";

const ACTIVITY_LIMIT = 10;

function routeHref(name) {
  return `#/routes/${encodeURIComponent(name)}`;
}

/** Items that need a person, built from the config, pool state, legacy key use, and connection health. */
export function attentionItems(config, pools, keys, connections = []) {
  const items = [];
  for (const conn of connections || []) {
    const state = (conn && conn.state) || {};
    const auth = state.auth;
    if (auth === "expired" || auth === "logged_out" || auth === "expiring") {
      const statusText = authLabel(state);
      const detailParts = [conn.provider, conn.kind];
      if (state.plan) detailParts.push(state.plan);
      if (state.last_error) detailParts.push(state.last_error);
      items.push({
        tone: auth === "expiring" ? "warning" : "negative",
        title: `Connection ${conn.id}: ${statusText}`,
        detail: detailParts.join(" · "),
        action: { label: "Open connection", href: connectionHash(conn.id) },
      });
    }
  }
  for (const [name, sanction] of Object.entries(config.route_sanctions || {})) {
    if (sanction.sanction === "needs_ack") {
      items.push({
        tone: "warning",
        ring: true,
        title: `Route ${name} needs acknowledgement`,
        detail: (sanction.sanction_reasons || []).join(" · ") || "Outside the official surface",
        action: { label: "Open route", href: routeHref(name) },
      });
    } else if (sanction.ack_stale) {
      items.push({
        tone: "warning",
        title: `The acknowledgement for ${name} is out of date`,
        detail: "The route changed after it was acknowledged. Acknowledge it again.",
        action: { label: "Open route", href: routeHref(name) },
      });
    }
  }
  for (const [poolName, pool] of Object.entries(pools.pools || {})) {
    const blocked = (pool.candidates || []).filter((candidate) => BLOCKED_STATES.has(candidate.state));
    if (blocked.length === 0) continue;
    const authExpired = blocked.some((candidate) => candidate.state === "auth_expired");
    items.push({
      tone: authExpired ? "negative" : "warning",
      title: `Pool ${poolName}: ${blocked.length} of ${pool.candidates.length} candidates blocked`,
      detail: blocked
        .map((candidate) => {
          const state = candidate.state === "auth_expired" ? "auth expired" : "limited";
          return candidate.until ? `${candidate.alias} ${state} until ${timeLabel(candidate.until)}` : `${candidate.alias} ${state}`;
        })
        .join(" · "),
    });
  }
  const legacy = keys.legacy || {};
  if (legacy.use_count > 0) {
    items.push({
      tone: "warning",
      title: `The legacy token was used ${count(legacy.use_count)} times since restart`,
      detail: legacy.last_used_at ? `Last used ${timeLabel(legacy.last_used_at)}` : "Replace it with a client API key.",
      action: { label: "Open Legacy admin", href: LEGACY_HREF },
    });
  }
  return items;
}

function attentionRow(item) {
  return el("div", { class: "attention-item" },
    item.ring ? dot("ring-warning") : dot(item.tone),
    el("div", { class: "attention-text" },
      el("span", {}, item.title),
      el("span", { class: "row-sub" }, item.detail)),
    item.action ? el("a", { href: item.action.href, class: "small" }, item.action.label) : null,
  );
}

function attentionCard() {
  const body = el("div", { class: "attention" }, el("p", { class: "card-body muted" }, "Loading…"));
  const tally = el("span", { class: "mono muted small" }, "");
  const card = el("section", { class: "card", "aria-label": "Needs attention" },
    el("div", { class: "card-head" }, el("h2", { class: "card-title" }, "Needs attention"), tally),
    body);
  return { card, body, tally };
}

function activityCard() {
  const body = el("div", {}, el("p", { class: "card-body muted" }, "Loading…"));
  const card = el("section", { class: "card", "aria-label": "Recent activity" },
    el("div", { class: "card-head" }, el("h2", { class: "card-title" }, "Recent activity"),
      el("span", { class: "small muted" }, "Latest requests")),
    body);
  return { card, body };
}

function quotaCard() {
  const body = el("div", {}, el("p", { class: "card-body muted" }, "Loading…"));
  const card = el("section", { class: "card", "aria-label": "Subscription quota" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Quota"),
      el("span", { class: "small muted" }, "Usage by window")),
    body);
  return { card, body };
}

function renderQuotaList(connections) {
  const subs = (connections || []).filter((conn) => conn && conn.kind === "subscription");
  if (subs.length === 0) {
    return el("p", { class: "card-body muted" }, "No subscription connections configured.");
  }
  return el("div", { class: "quota-list" }, subs.map((conn) => {
    const state = conn.state || {};
    const quotaVia = conn.quota_from || state.quota_via || null;
    const bars = renderQuotaRows(state.quota, { via: quotaVia });
    return el("div", { class: "quota-row" },
      el("div", { class: "quota-conn-meta" },
        el("div", { class: "conn-row-top" },
          el("a", { class: "row-title mono", href: connectionHash(conn.id) }, conn.id),
          el("span", { class: "row-status mono small" }, dot(authTone(state.auth)), authLabel(state))),
        el("span", { class: "row-sub" },
          [conn.provider, state.plan, state.cli_version].filter(Boolean).join(" · "))),
      bars || el("span", { class: "small muted" }, "No quota telemetry yet"));
  }));
}

function statusTone(status) {
  if (status === "succeeded" || status === "completed") return "positive";
  if (status === "failed" || status === "error") return "negative";
  return "";
}

function activityTable(items) {
  if (items.length === 0) {
    return el("p", { class: "card-body muted" }, "No requests yet.");
  }
  return el("div", { class: "table-scroll" },
    el("table", { class: "table" },
      el("thead", {}, el("tr", {},
        el("th", {}, "Time"), el("th", {}, "Alias"), el("th", {}, "Status"),
        el("th", { class: "num" }, "Tokens in"), el("th", { class: "num" }, "Tokens out"))),
      el("tbody", {}, items.map((row) => el("tr", {},
        el("td", { class: "mono small" }, timeLabel(row.received_at)),
        el("td", { class: "mono small" }, row.model || "—"),
        el("td", { class: "small" },
          el("span", { class: "row-status" }, dot(statusTone(row.status)), row.status || "—")),
        el("td", { class: "mono small num" }, count(row.tokens_in)),
        el("td", { class: "mono small num" }, count(row.tokens_out))))),
    ),
  );
}

export async function renderDashboard(main, { config, counts }) {
  const stamp = new Date().toLocaleString("en-US", { hour12: false });
  const attention = attentionCard();
  const quota = quotaCard();
  const activity = activityCard();
  main.append(
    el("header", { class: "page-head" },
      el("h1", { class: "page-title" }, "Dashboard"),
      el("span", { class: "mono small muted" }, stamp)),
    attention.card,
    quota.card,
    activity.card,
  );

  const [pools, keys, interactions, connectionsRes] = await Promise.allSettled([
    api.poolState(),
    api.apiKeys(),
    api.interactions(ACTIVITY_LIMIT),
    api.connections(),
  ]);
  const connections = connectionsRes.status === "fulfilled" && Array.isArray(connectionsRes.value && connectionsRes.value.connections)
    ? connectionsRes.value.connections
    : [];

  if (pools.status === "fulfilled" && keys.status === "fulfilled") {
    const items = attentionItems(config, pools.value, keys.value, connections);
    counts.attention = items.length;
    setNavCount("dashboard", items.length);
    attention.tally.textContent = `${items.length} ${items.length === 1 ? "item" : "items"}`;
    attention.body.replaceChildren(...(items.length === 0
      ? [el("p", { class: "card-body muted" }, "Nothing needs attention.")]
      : items.map(attentionRow)));
  } else {
    const reason = pools.status === "rejected" ? pools.reason : keys.reason;
    attention.body.replaceChildren(el("div", { class: "card-body stack" },
      errorLine(`Attention data is unavailable: ${reason.message}`),
      el("p", { class: "hint" }, "Route acknowledgements below are still read from the configuration.")));
    // The route items come from the config alone, so they still show.
    const routeItems = attentionItems(config, { pools: {} }, { legacy: {} }, connections);
    attention.body.append(...routeItems.map(attentionRow));
  }

  if (connectionsRes.status === "fulfilled") {
    quota.body.replaceChildren(renderQuotaList(connections));
  } else {
    quota.body.replaceChildren(el("div", { class: "card-body" },
      errorLine(`Quota data is unavailable: ${connectionsRes.reason.message}`)));
  }

  if (interactions.status === "fulfilled") {
    activity.body.replaceChildren(activityTable(interactions.value.items || []));
  } else {
    activity.body.replaceChildren(el("div", { class: "card-body" },
      errorLine(`Recent activity is unavailable: ${interactions.reason.message}`)));
  }
}
