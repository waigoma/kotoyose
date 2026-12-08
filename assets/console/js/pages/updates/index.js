import { api } from "../../core/api.js";
import { el, preservingFocus } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { pageHeader } from "../../components/page.js";
import { errorState, loadingState } from "../../components/states.js";
import { updatesCard } from "./view.js";

const pollInterval = 1000;
const restartTimeout = 90000;
const pollingPhases = new Set(["checking", "downloading", "waiting"]);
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
  let pending = false;
  let view;
  let requestError;
  let healthController;
  let reloadTimer;

  function draw() {
    if (!active) return;
    preservingFocus(body, () => body.replaceChildren(view
      ? updatesCard(view, run, pending, requestError)
      : card({ body: errorState(requestError,
        el("button", { class: "btn", type: "button", disabled: pending, onclick: () => load() }, "Try again")) })));
  }

  function reconnect() {
    healthController = new AbortController();
    let failed = false;
    function reload() {
      clearTimeout(timer);
      clearTimeout(reloadTimer);
      healthController.abort();
      if (active) location.reload();
    }
    async function probe() {
      let ok = false;
      try {
        const response = await fetch("/health", {
          cache: "no-store", credentials: "omit", signal: healthController.signal,
        });
        ok = response.ok;
      } catch {
        // A disconnected host counts as a failed health probe.
      }
      if (!active || healthController.signal.aborted) return;
      if (failed && ok) {
        reload();
        return;
      }
      failed ||= !ok;
      timer = setTimeout(probe, pollInterval);
    }
    reloadTimer = setTimeout(reload, restartTimeout);
    void probe();
  }

  async function load(actionError = null) {
    if (!active || pending) return;
    pending = true;
    try {
      const previous = view;
      view = await api.hostUpdate();
      if (!active) return;
      requestError = actionError;
      if (previous && previous.phase !== view.phase) void refreshHost?.();
    } catch (error) {
      if (!active) return;
      if (error.status === 0 && view?.supervised && view.phase === "waiting") {
        view = { ...view, phase: "restarting" };
      } else {
        requestError = actionError || error.message;
      }
    } finally {
      pending = false;
    }
    if (!active) return;
    draw();
    if (view?.phase === "restarting" && view.supervised !== false) reconnect();
    else if (pollingPhases.has(view?.phase) || view?.phase === "restarting") {
      timer = setTimeout(load, pollInterval);
    }
  }

  async function run(action) {
    if (pending || !active) return;
    clearTimeout(timer);
    pending = true;
    requestError = null;
    draw();
    let actionError = null;
    try {
      await actions[action]();
      // The server can exit before the first follow-up snapshot.
      if (action === "apply" || action === "interrupt") view = { ...view, phase: "waiting" };
    } catch (error) {
      actionError = error.message;
    } finally {
      pending = false;
      if (active) {
        void refreshHost?.();
        await load(actionError);
      }
    }
  }

  void load();
  return () => {
    active = false;
    clearTimeout(timer);
    clearTimeout(reloadTimer);
    healthController?.abort();
  };
}
