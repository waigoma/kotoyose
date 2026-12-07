// Usage: overview stat cards, 24h hourly SVG chart, and auto-refreshing recent requests feed.

import { api } from "../../core/api.js";
import { card, statGrid } from "../../components/card.js";
import { pageHeader } from "../../components/page.js";
import { errorState, loadingState } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { clockLabel } from "../../core/format.js";
import { hourlyCard } from "./chart.js";
import { recentTable } from "./recent.js";
import { statCards, statsError } from "./stats.js";

const REFRESH_MS = 10_000;
const RECENT_LIMIT = 25;

export async function renderUsage(main) {
  main.classList.add("main--wide");
  const statusStamp = el("span", { class: "mono small muted" }, "Loading…");
  const statsGrid = statGrid(statCards({}));
  const hourly = hourlyCard();
  const recentBody = el("div", {}, loadingState());
  const recentCard = card({
    title: "Recent requests",
    actions: el("span", { class: "small muted" }, `Latest ${RECENT_LIMIT}`),
    flush: true,
    body: recentBody,
    ariaLabel: "Recent requests",
  });

  main.append(
    pageHeader({
      title: "Usage",
      subtitle: "Request volume, token usage, and recent activity.",
      actions: statusStamp,
    }),
    statsGrid,
    hourly.node,
    recentCard,
  );

  let disposed = false;
  let inFlight = false;
  let timer = null;

  function stopTimer() {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  }

  function cleanup() {
    if (disposed) return;
    disposed = true;
    stopTimer();
    document.removeEventListener("visibilitychange", onVisibilityChange);
  }

  async function loadData() {
    if (disposed || !main.isConnected) {
      cleanup();
      return;
    }
    if (inFlight) return;
    inFlight = true;
    try {
      const [statsRes, hourlyRes, recentRes] = await Promise.allSettled([
        api.stats(),
        api.hourlyStats(24),
        api.interactions(RECENT_LIMIT, { includeSubagents: true }),
      ]);
      if (disposed || !main.isConnected) {
        cleanup();
        return;
      }

      if (statsRes.status === "fulfilled") statsGrid.replaceChildren(...statCards(statsRes.value));
      else statsGrid.replaceChildren(statsError(statsRes.reason.message));

      if (hourlyRes.status === "fulfilled") hourly.update((hourlyRes.value && hourlyRes.value.items) || []);
      else hourly.showError(hourlyRes.reason.message);

      recentBody.replaceChildren(recentRes.status === "fulfilled"
        ? recentTable((recentRes.value && recentRes.value.items) || [])
        : errorState(`Recent requests are unavailable: ${recentRes.reason.message}`));

      statusStamp.textContent = document.hidden
        ? "Auto-refresh paused"
        : `Auto-refresh 10s · ${clockLabel(new Date().toISOString())}`;
    } finally {
      inFlight = false;
    }
  }

  function startTimer() {
    stopTimer();
    if (disposed || document.hidden) return;
    timer = setInterval(() => {
      if (disposed || !main.isConnected) {
        cleanup();
        return;
      }
      if (!document.hidden) loadData();
    }, REFRESH_MS);
  }

  function onVisibilityChange() {
    if (disposed || !main.isConnected) {
      cleanup();
      return;
    }
    if (document.hidden) {
      stopTimer();
      statusStamp.textContent = "Auto-refresh paused";
    } else {
      loadData();
      startTimer();
    }
  }

  document.addEventListener("visibilitychange", onVisibilityChange);
  await loadData();
  if (!disposed && main.isConnected && !document.hidden) startTimer();
  return cleanup;
}
