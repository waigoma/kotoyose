// Executions: conversation/session list on the left, ordered turns with resume lineage and live polled events on the right.

import { pageHeader } from "../../components/page.js";
import { el } from "../../core/dom.js";
import { continueSource, loadDetail, openExecutionPeek } from "./detail.js";
import { fetchSessionsPage, pageItems, sessionsCard } from "./list.js";
import { parseRoute } from "./routes.js";

export async function renderExecutions(main, { rest, config }) {
  main.classList.add("main--wide");
  const route = parseRoute(rest);
  const activeStreams = new Set();
  const activeTimers = new Set();
  let disposed = false;

  const isAlive = () => !disposed && main.isConnected;
  const registerStream = (source) => { activeStreams.add(source); };
  const registerTimer = (timer) => { activeTimers.add(timer); };
  const cleanup = () => {
    disposed = true;
    for (const timer of activeTimers) clearTimeout(timer);
    activeTimers.clear();
    for (const source of activeStreams) {
      try {
        source.close();
      } catch (err) {
        // Ignore close errors.
      }
    }
    activeStreams.clear();
  };

  let sessions = [];
  let sessionsTotal = null;
  let sessionsError = null;
  const sessionsPromise = fetchSessionsPage()
    .then((res) => {
      sessions = pageItems(res);
      sessionsTotal = (res && typeof res.total === "number") ? res.total : sessions.length;
    })
    .catch((err) => { sessionsError = err; });

  const [, detail] = await Promise.all([sessionsPromise, loadDetail(route)]);
  if (!isAlive()) {
    cleanup();
    return cleanup;
  }

  const list = sessionsCard({
    sessions, total: sessionsTotal, error: sessionsError, target: detail.target, isAlive, registerTimer,
  });
  main.append(
    pageHeader({
      title: "Executions",
      subtitle: "Browse conversations, inspect turns, and follow live activity.",
      actions: el("a", { class: "btn", href: "#/usage" }, "View usage"),
    }),
    list,
  );

  const peekBody = route.mode !== "empty"
    ? openExecutionPeek({
      ...detail.props, registerStream, isAlive, config, onRename: list.updateTitle, source: continueSource(route),
    })
    : null;
  const targetId = detail.props.targetId;
  if (peekBody && targetId) {
    const targetNode = peekBody.querySelector(`[data-interaction-id="${targetId}"]`);
    if (targetNode && typeof targetNode.scrollIntoView === "function") targetNode.scrollIntoView({ block: "nearest" });
  }
  return cleanup;
}
