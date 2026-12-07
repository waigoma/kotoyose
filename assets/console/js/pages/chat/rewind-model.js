import { stripNotices } from "./agent-notice.js";
import { isInProgressInteraction } from "./turn-status.js";

export const REWIND_CONFIRM_TITLE = "Rewind to before this message?";
export const REWIND_CONFIRM_FORK = "The conversation forks; the original stays in the sidebar.";
export const REWIND_CONFIRM_FILES = "Only the conversation goes back — file changes stay.";
export const REWIND_CONFIRM = `${REWIND_CONFIRM_TITLE} ${REWIND_CONFIRM_FORK} ${REWIND_CONFIRM_FILES}`;

export const REWIND_LABEL = "Rewind to before this message";

function hasUserContentInMessages(messages) {
  if (!Array.isArray(messages)) return false;
  return messages.some((message) => {
    if (message?.role !== "user") return false;
    if (typeof message.content === "string") {
      return Boolean(stripNotices(message.content));
    }
    if (Array.isArray(message.content)) {
      return message.content.some((part) => {
        if (!part) return false;
        if (part.type === "text") return Boolean(stripNotices(part.text));
        return true;
      });
    }
    return message.content === undefined;
  });
}

export function hasUserMessage(turn) {
  if (!turn || typeof turn !== "object") return false;
  if ((turn.turn_origin ?? turn.metadata?.turn_origin) === "wake") return false;
  return Boolean(
    stripNotices(turn.prompt)
    || turn.attachments?.length
    || hasUserContentInMessages(turn.metadata?.messages),
  );
}

export function canRewind(turn, { running, source }) {
  return Boolean(source && !running && turn.id != null && hasUserMessage(turn) && !isInProgressInteraction(turn));
}

export function rewindDraft({ source, provider, runtime, turns, inherited = [] }, turn) {
  const index = turns.findIndex(({ id }) => id === turn.id);
  if (index < 0) return null;
  const text = stripNotices(turn.prompt ?? "");
  const storedContent = Array.isArray(turn.metadata?.messages)
    ? turn.metadata.messages.findLast((message) => message?.role === "user")?.content : null;
  const images = Array.isArray(storedContent) ? storedContent.filter((part) => part?.type === "image_url") : [];
  const restoredImages = images.flatMap((part, index) => {
    const dataUrl = part.image_url?.url;
    if (typeof dataUrl !== "string" || !/^data:image\/(png|jpeg|gif|webp);base64,/i.test(dataUrl)) return [];
    return [{ kind: "image", name: `Image ${index + 1}`, dataUrl }];
  });
  const attachments = turn.attachments ?? restoredImages;
  const attachmentsMissing = !turn.attachments && (images.length !== restoredImages.length || text.includes("<attached_file name="));
  const kept = [...inherited, ...turns.slice(0, index)];
  return {
    request: {
      source_session: source,
      source_provider: provider ?? undefined,
      source_runtime_session_id: runtime ?? undefined,
      before_interaction: turn.id,
    },
    text,
    attachments,
    attachmentsMissing,
    kept,
    divider: {
      kind: "rewind",
      cut_preview: [...text].slice(0, 40).join(""),
      turns_total: kept.length,
    },
  };
}

export function rewindFields(fields, draft) {
  return draft ? { ...fields, rewind: draft.request } : fields;
}
