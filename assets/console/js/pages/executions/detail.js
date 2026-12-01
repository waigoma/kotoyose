// Executions: loading a conversation / interaction and showing it in the side panel.

import { api } from "../../core/api.js";
import { rowMeta } from "../../components/list.js";
import { openPeek } from "../../components/peek.js";
import { emptyState, errorLine } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { count, shortId } from "../../core/format.js";
import { continuePanel } from "./continue.js";
import { EXECUTIONS_HASH, chatHref, conversationHref, turnSessionId } from "./routes.js";
import { computeResumeNotes, renderTurnCard } from "./turns.js";

const turnsLabel = (n) => `${n} ${n === 1 ? "turn" : "turns"}`;

async function loadInteraction(interactionId) {
  const interaction = await api.interaction(interactionId);
  const sid = turnSessionId(interaction);
  const target = {
    conversationKey: interaction.conversation_key || null,
    provider: interaction.provider || null,
    runtimeSessionId: sid,
  };
  if (!interaction.conversation_key) {
    return {
      target,
      props: {
        title: `Interaction #${interaction.id}`,
        subtitle: rowMeta(interaction.model, interaction.status),
        turns: [interaction],
        targetId: interaction.id,
      },
    };
  }
  const query = sid ? { runtimeSessionId: sid, provider: interaction.provider || null } : {};
  const sessionRes = await api.sessionDetail(interaction.conversation_key, query);
  let turns = (sessionRes && sessionRes.turns) || [];
  if (!turns.some((t) => t.id === interaction.id)) {
    turns = turns.length === 0 ? [interaction] : [...turns, interaction];
  }
  return {
    target,
    props: {
      title: sessionRes.title || interaction.conversation_key,
      subtitle: rowMeta(sessionRes.title ? interaction.conversation_key : null, turnsLabel(turns.length),
        sid ? `session ${shortId(sid)}` : null),
      turns,
      targetId: interaction.id,
    },
  };
}

async function loadSession(route) {
  const target = {
    conversationKey: route.conversationKey,
    provider: route.provider,
    runtimeSessionId: route.runtimeSessionId,
  };
  const sessionRes = await api.sessionDetail(route.conversationKey, {
    runtimeSessionId: route.runtimeSessionId,
    provider: route.provider,
  });
  const turns = (sessionRes && sessionRes.turns) || [];
  const sid = route.runtimeSessionId || (turns.length > 0 ? turnSessionId(turns[turns.length - 1]) : null);
  const totalIn = turns.reduce((sum, t) => sum + (t.tokens_in || 0), 0);
  const totalOut = turns.reduce((sum, t) => sum + (t.tokens_out || 0), 0);
  return {
    target,
    props: {
      title: sessionRes.title || route.conversationKey,
      session: {
        conversation_key: route.conversationKey,
        title: sessionRes.title,
        custom_title: sessionRes.custom_title,
        query: { runtimeSessionId: route.runtimeSessionId, provider: route.provider },
      },
      subtitle: rowMeta(turnsLabel(turns.length), sid ? `session ${shortId(sid)}` : null,
        `${count(totalIn)} → ${count(totalOut)} tokens`),
      turns,
      targetId: null,
    },
  };
}

/**
 * Fetch what the route points at.
 * @returns {Promise<{ target: object|null, props: object }>} `target` marks the matching list row; `props` feed `openExecutionPeek`.
 */
export async function loadDetail(route) {
  if (route.mode === "interaction") {
    try {
      return await loadInteraction(route.interactionId);
    } catch (err) {
      return { target: null, props: { errorMsg: `Could not load interaction #${route.interactionId}: ${err.message}` } };
    }
  }
  if (route.mode === "session") {
    try {
      return await loadSession(route);
    } catch (err) {
      return {
        target: { conversationKey: route.conversationKey, provider: route.provider, runtimeSessionId: route.runtimeSessionId },
        props: { errorMsg: `Could not load conversation "${route.conversationKey}": ${err.message}` },
      };
    }
  }
  return { target: null, props: { turns: null } };
}

/** The `source_*` fields that `handoffPreview` / `continueSession` take for a session route. */
export function continueSource(route) {
  if (route.mode !== "session") return null;
  return {
    source_conversation_key: route.conversationKey,
    ...(route.provider ? { source_provider: route.provider } : {}),
    ...(route.runtimeSessionId ? { source_runtime_session_id: route.runtimeSessionId } : {}),
  };
}

function lineageNote(turns) {
  for (const turn of turns) {
    let metadata = turn.metadata;
    if (typeof metadata === "string") {
      try { metadata = JSON.parse(metadata); } catch { continue; }
    }
    const parent = metadata && (metadata.parent_conversation_key || metadata.forked_from);
    if (typeof parent === "string" && parent) {
      return el("span", { class: "small muted" }, "Forked from ",
        el("a", { class: "mono", href: conversationHref(parent) }, parent));
    }
  }
  return null;
}

/** "Open in Chat" + "Rename" for the panel header; Rename swaps in an inline title form. */
function sessionActions({ session, keySubtitle, isAlive, onRename }) {
  const rawKey = session.conversation_key;
  const area = el("span", { class: "row-actions" });
  const openChat = el("a", { class: "btn btn-sm btn-primary", href: chatHref(rawKey, session.query || {}) }, "Open in Chat");
  const rename = el("button", { type: "button", class: "btn btn-sm" }, "Rename");
  const showActions = () => area.replaceChildren(openChat, rename);
  showActions();

  rename.addEventListener("click", () => {
    const input = el("input", {
      type: "text", class: "input", maxlength: 160, "aria-label": "Session title",
      value: session.custom_title || session.title || "",
    });
    const save = el("button", { type: "submit", class: "btn btn-sm" }, "Save");
    const reset = el("button", { type: "button", class: "btn btn-sm" }, "Reset");
    const cancel = el("button", { type: "button", class: "btn btn-sm" }, "Cancel");
    const status = el("span", { "aria-live": "polite" });
    const form = el("form", {}, input, save, reset, cancel, status);
    let saving = false;
    const setDisabled = (disabled) => { save.disabled = reset.disabled = cancel.disabled = input.disabled = disabled; };
    const persist = async (nextTitle) => {
      if (saving) return;
      saving = true;
      setDisabled(true);
      try {
        const saved = await api.setSessionTitle(rawKey, nextTitle);
        const latest = await api.sessionDetail(rawKey, session.query);
        if (!isAlive()) return;
        session.custom_title = saved.title;
        session.title = latest.title;
        const heading = document.getElementById("peek-dialog-title");
        if (heading) {
          heading.textContent = latest.title || rawKey;
          heading.className = latest.title ? "card-title peek-title" : "card-title peek-title mono";
        }
        keySubtitle.textContent = latest.title ? rawKey : "";
        onRename(rawKey, latest.title, saved.title);
        showActions();
      } catch (err) {
        if (isAlive()) status.replaceChildren(errorLine(err.message));
      } finally {
        saving = false;
        setDisabled(false);
      }
    };
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      return persist(input.value.trim() || null);
    });
    reset.addEventListener("click", () => persist(null));
    cancel.addEventListener("click", showActions);
    area.replaceChildren(form);
    input.focus();
  });
  return area;
}

/**
 * Open the side panel for a conversation or interaction (or the error that replaced it).
 * @returns the panel body, or null when there is nothing to show
 */
export function openExecutionPeek({ title, subtitle, turns, targetId, errorMsg, registerStream, isAlive, source, config, session, onRename }) {
  const onClose = () => { location.hash = EXECUTIONS_HASH; };
  if (errorMsg) {
    return openPeek({
      title: "Execution unavailable",
      subtitle: null,
      body: el("div", { class: "stack" }, errorLine(errorMsg), el("a", { href: EXECUTIONS_HASH }, "Back to executions")),
      onClose,
    });
  }
  if (!turns) return null;
  const resumeNotes = computeResumeNotes(turns);
  const keySubtitle = el("span", { class: "mono" }, session?.title ? session.conversation_key : "");
  const actions = session ? sessionActions({ session, keySubtitle, isAlive, onRename }) : el("span", { class: "row-actions" });
  return openPeek({
    title,
    titleMono: !session?.title,
    subtitle: el("span", { class: "stack" }, keySubtitle, subtitle, lineageNote(turns), actions),
    body: el("div", { class: "turns-list" },
      source && turns.length ? continuePanel(source, config, isAlive) : null,
      turns.length ? null : emptyState("No turns found for this conversation."),
      turns.map((turn, idx) =>
        renderTurnCard(turn, idx, resumeNotes[idx], turn.id === targetId, registerStream, isAlive))),
    onClose,
  });
}
