import { api } from "../../core/api.js";
import { el, preservingFocus } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { pageHeader } from "../../components/page.js";
import { errorState, loadingState } from "../../components/states.js";
import { updatesCard } from "./view.js";

const pollInterval = 1000;
const restartTimeout = 90000;
const pollingPhases = new Set(["checking", "downloading", "waiting"]);
const restartPhases = new Set(["waiting", "restarting"]);
const actions = {
  check: () => api.hostUpdateCheck(),
  download: () => api.hostUpdateDownload(),
  apply: () => api.hostUpdateApply(false),
  interrupt: () => api.hostUpdateApply(true),
  cancel: () => api.hostUpdateCancel(),
};

export function renderUpdates(main, { title = "Updates", refreshHost } = {}) {
  const body = el("div", {}, card({ body: loadingState() }));
  main.append(pageHeader({ title, subtitle: "Kotoyose on this host." }), body);
  let active = true;
  let timer;
  let actionInFlight;
  let pollController;
  let view;
  let requestError;
  let healthController;
  let reloadTimer;

  function draw() {
    if (!active) return;
    preservingFocus(body, () => body.replaceChildren(view
      ? updatesCard(view, run, actionInFlight, requestError)
      : card({ body: errorState(requestError,
        el("button", { class: "btn", type: "button", disabled: Boolean(pollController), onclick: () => load() }, "Try again")) })));
  }

  function reload() {
    clearTimeout(timer);
    clearTimeout(reloadTimer);
    healthController?.abort();
    if (active) location.reload();
  }

  function reconnect(previousVersion) {
    healthController = new AbortController();
    let failed = false;
    async function probe() {
      let ok = false;
      let version;
      try {
        const response = await fetch("/health", {
          cache: "no-store", credentials: "omit", signal: healthController.signal,
        });
        ok = response.ok;
        if (ok) version = (await response.json?.())?.version;
      } catch {
        // A disconnected host counts as a failed health probe.
      }
      if (!active || healthController.signal.aborted) return;
      if (ok && (failed || (version && previousVersion && version !== previousVersion))) {
        reload();
        return;
      }
      failed ||= !ok;
      timer = setTimeout(probe, pollInterval);
    }
    reloadTimer = setTimeout(reload, restartTimeout);
    void probe();
  }

  async function load({ action, actionError } = {}) {
    if (!active || actionInFlight || pollController) return;
    const controller = new AbortController();
    pollController = controller;
    const previous = view;
    const restartPending = restartPhases.has(previous?.phase);
    try {
      const next = await api.hostUpdate({
        signal: controller.signal,
        redirectOnUnauthorized: !restartPending,
      });
      if (!active || controller.signal.aborted) return;
      const previousVersion = previous?.running?.version;
      const nextVersion = next.running?.version;
      const versionChanged = previousVersion && nextVersion && previousVersion !== nextVersion;
      // Cancellation, swap failure, and an unsupervised install can resolve without a restart.
      const resolvedLocally = (action === "cancel" && next.phase === "ready")
        || next.phase === "failed" || (next.phase === "installed" && next.supervised === false);
      if (versionChanged || (restartPending && !restartPhases.has(next.phase) && !resolvedLocally)) {
        reload();
        return;
      }
      view = next;
      requestError = actionError;
    } catch (error) {
      if (!active || controller.signal.aborted) return;
      if (restartPending && error.status === 401) {
        reload();
        return;
      }
      if (restartPending && previous.supervised && error.status === 0) {
        view = { ...previous, phase: "restarting" };
      } else {
        requestError = actionError || error.message;
      }
    } finally {
      if (pollController === controller) pollController = undefined;
    }
    if (view?.phase === "restarting" && view.supervised !== false) {
      draw();
      reconnect(previous?.running?.version ?? view.running?.version);
      return;
    }
    if (action || (previous && previous.phase !== view?.phase)) void refreshHost?.();
    draw();
    if (pollingPhases.has(view?.phase) || view?.phase === "restarting") {
      timer = setTimeout(load, pollInterval);
    }
  }

  async function run(action) {
    if (actionInFlight || !active) return;
    clearTimeout(timer);
    pollController?.abort();
    pollController = undefined;
    actionInFlight = action;
    requestError = null;
    draw();
    let actionError;
    try {
      await actions[action]();
      // The server can exit before the first follow-up snapshot.
      if (action === "apply" || action === "interrupt") view = { ...view, phase: "waiting" };
    } catch (error) {
      actionError = error.message;
    } finally {
      actionInFlight = undefined;
      await load({ action, actionError });
    }
  }

  void load();
  return () => {
    active = false;
    clearTimeout(timer);
    clearTimeout(reloadTimer);
    healthController?.abort();
    pollController?.abort();
  };
}
