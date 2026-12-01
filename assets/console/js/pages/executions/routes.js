// Executions: route parsing and the links between its views.

import { encodeSegment as enc } from "../../core/api.js";

export const EXECUTIONS_HASH = "#/executions";

/** Link to a conversation, pinned to a provider session when the row has one. */
export function sessionHref(session) {
  const key = enc(session.conversation_key || "");
  if (!session.provider && !session.runtime_session_id) return `${EXECUTIONS_HASH}/session/${key}`;
  return `${EXECUTIONS_HASH}/session/${key}/${enc(session.provider || "~")}/${enc(session.runtime_session_id || "~")}`;
}

export function conversationHref(conversationKey) {
  return `${EXECUTIONS_HASH}/session/${enc(conversationKey)}`;
}

/** The same conversation in Chat. */
export function chatHref(conversationKey, query = {}) {
  const key = enc(conversationKey);
  if (!query.provider && !query.runtimeSessionId) return `#/chat/${key}`;
  return `#/chat/${key}/${enc(query.provider || "~")}/${enc(query.runtimeSessionId || "~")}`;
}

/** `rest` is the route after `#/executions`: nothing, `session/<key>[/<provider>/<id>]`, `<key>`, or an interaction id. */
export function parseRoute(rest) {
  if (!rest || rest.length === 0) return { mode: "empty" };
  if (rest[0] === "session" && rest[1]) {
    return {
      mode: "session",
      conversationKey: rest[1],
      provider: rest[2] && rest[2] !== "~" ? rest[2] : null,
      runtimeSessionId: rest[3] && rest[3] !== "~" ? rest[3] : null,
    };
  }
  if (rest.length === 1 && /^\d+$/.test(rest[0])) return { mode: "interaction", interactionId: Number(rest[0]) };
  if (rest.length === 1) return { mode: "session", conversationKey: rest[0], provider: null, runtimeSessionId: null };
  return { mode: "empty" };
}

export function isSelectedSession(session, target) {
  if (!target || !target.conversationKey) return false;
  if (session.conversation_key !== target.conversationKey) return false;
  if (target.runtimeSessionId && session.runtime_session_id !== target.runtimeSessionId) return false;
  if (target.provider && session.provider !== target.provider) return false;
  return true;
}

export function turnSessionId(turn) {
  return (turn && (turn.runtime_session_id || turn.claude_session_id)) || null;
}
