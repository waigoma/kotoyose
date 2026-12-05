import { confirmDialog } from "../../components/confirm.js";
import { el } from "../../core/dom.js";
import { turnStore } from "./turn-store.js";
import { replaceChatHash } from "./helpers.js";
import { canRewind, rewindDraft, REWIND_CONFIRM, REWIND_LABEL } from "./rewind-model.js";
import { renderHistoricalTurn } from "./timeline.js";

export function rewindButton(chat, turn) {
  const source = chat.conversationKey;
  const options = () => ({ source, running: chat.isStreaming() });
  if (!canRewind(turn, { source, running: false })) return null;
  const button = el("button", { type: "button", class: "btn btn-sm chat-rewind-action", "aria-label": REWIND_LABEL, title: REWIND_LABEL }, "↺");
  button.hidden = !canRewind(turn, options());
  button.addEventListener("click", async () => {
    if (!canRewind(turn, options())) return;
    const draft = rewindDraft({
      source, provider: chat.sourceProvider, runtime: chat.sourceRuntimeSessionId,
      turns: chat.turns, inherited: chat.rewindContext,
    }, turn);
    if (!draft) return;
    if (!await confirmDialog({
      title: REWIND_CONFIRM,
      message: draft.attachmentsMissing ? "Attachments are not restored" : null,
      confirmLabel: "Rewind",
    })) return;
    if (!chat.isAlive() || chat.conversationKey !== source || !canRewind(turn, options())) return;
    chat.rewindDraft = draft;
    chat.rewindContext = draft.kept;
    chat.conversationKey = null;
    chat.sourceProvider = null;
    chat.sourceRuntimeSessionId = null;
    chat.sessionTitle = null;
    chat.sessionCustomTitle = null;
    chat.turns = [];
    chat.lastRunTarget = null;
    chat.sessionLastModel = null;
    chat.handoff = draft.divider;
    chat.pendingHandoff = null;
    chat.attachments = draft.attachments.slice();
    chat.textarea.value = draft.text;
    chat.sessionEvents?.setTurns([]);
    chat.showDelegatedFrom(null);
    turnStore.setOpenConversation(null);
    chat.bindLiveTurn(null);
    chat.resetSettingsBaseline();
    chat.resetPanels?.();
    chat.renderAttachments();
    chat.updateHeader();
    chat.renderTurns();
    chat.renderSessionList?.();
    chat.fitTextarea?.();
    chat.syncSendButton();
    replaceChatHash();
    chat.textarea.focus();
  });
  return button;
}

export function rewindContextView(turns = []) {
  if (!turns.length) return null;
  return el("div", { class: "chat-rewind-context", "aria-label": "Kept conversation context" },
    ...turns.flatMap((turn) => renderHistoricalTurn({ ...turn, id: null })));
}
