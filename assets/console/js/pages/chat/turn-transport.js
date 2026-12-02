// Reconnectable SSE transport loop for Console chat turns (no DOM, no store state).

import { readSseStream } from "./sse.js";

export const RECONNECT_DELAYS_MS = Object.freeze([0, 50, 200, 500, 1000]);

const NON_RETRYABLE_STATUSES = new Set([400, 404, 409]);
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function isNonRetryableError(err) {
  return NON_RETRYABLE_STATUSES.has(err?.status);
}

export async function runTurnStream({
  openInitial = null,
  attach,
  getTurnId,
  getLastSeq,
  signal,
  delays = RECONNECT_DELAYS_MS,
  onHeaders,
  onFrame,
  onComplete,
  onCancelled,
  onFail,
}) {
  let nextSource = openInitial ? "start" : "attach";
  let retries = 0;

  async function waitRetryOrFail(err) {
    if (!getTurnId() || isNonRetryableError(err) || retries >= delays.length) {
      onFail(err);
      return false;
    }
    await delay(delays[retries++]);
    nextSource = "attach";
    return true;
  }

  while (!signal.aborted) {
    let response;
    try {
      response = nextSource === "attach"
        ? await attach(getTurnId(), getLastSeq(), signal)
        : await openInitial(signal);
    } catch (err) {
      if (err?.name === "AbortError" || signal.aborted) return;
      if (!(await waitRetryOrFail(err))) return;
      continue;
    }

    onHeaders(response);

    let outcome = "eof";
    try {
      await readSseStream(response, (frame) => {
        const result = onFrame(frame);
        if (result.control === "duplicate") return true;
        // Any non-duplicate frame means this connection delivered live/replay data; reset retry budget.
        retries = 0;
        if (
          result.control === "done"
          || result.control === "lagged"
          || result.control === "error"
          || result.control === "cancelled"
        ) {
          outcome = result.control;
          return false;
        }
        return true;
      });
    } catch (err) {
      if (err?.name === "AbortError" || signal.aborted) return;
      if (!(await waitRetryOrFail(err))) return;
      continue;
    }

    if (outcome === "done") {
      onComplete();
      return;
    }
    if (outcome === "error") {
      return;
    }
    if (outcome === "cancelled") {
      onCancelled();
      return;
    }
    if (outcome === "lagged") {
      if (!getTurnId()) {
        onFail(new Error("Stream lagged"));
        return;
      }
      retries = 0;
      nextSource = "attach";
      continue;
    }

    // EOF before [DONE]: only legacy non-detached mocks without a turnId treat EOF as completed.
    if (!getTurnId()) {
      onComplete();
      return;
    }
    if (!(await waitRetryOrFail(new Error("Connection lost")))) return;
  }
}
