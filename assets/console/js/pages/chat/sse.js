// Pure SSE frame parser (no DOM dependencies).

/** Parse a single SSE block into `{ id, event, data }`, or null when it carries no `data:` lines. */
export function parseSseBlock(block) {
  const normalized = String(block || "").replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");
  let id = null;
  let event = "";
  const dataLines = [];

  for (const line of lines) {
    if (!line || line.startsWith(":")) continue;
    if (line.startsWith("id:")) {
      const rawId = line.slice(3).replace(/^ /, "").trim();
      if (/^-?\d+$/.test(rawId)) id = Number(rawId);
    } else if (line.startsWith("event:")) {
      event = line.slice(6).replace(/^ /, "").trim();
    } else if (line.startsWith("data:")) {
      dataLines.push(line.slice(5).replace(/^ /, ""));
    }
  }

  if (!dataLines.length) return null;
  return { id, event, data: dataLines.join("\n") };
}

/** Create an incremental SSE parser that emits `{ id, event, data }` frames to `onFrame`. */
export function createSseParser(onFrame) {
  let buffer = "";
  let stopped = false;

  function emitCompleteBlocks() {
    let splitIdx;
    while (!stopped && (splitIdx = buffer.indexOf("\n\n")) !== -1) {
      const block = buffer.slice(0, splitIdx);
      buffer = buffer.slice(splitIdx + 2);
      const frame = parseSseBlock(block);
      if (frame && onFrame(frame) === false) {
        stopped = true;
        return;
      }
    }
  }

  return {
    feed(chunkText) {
      if (stopped || !chunkText) return !stopped;
      buffer += chunkText;
      buffer = buffer.replace(/\r\n/g, "\n");
      emitCompleteBlocks();
      return !stopped;
    },
    flush() {
      if (stopped) return false;
      buffer = buffer.replace(/\r/g, "\n");
      emitCompleteBlocks();
      if (!stopped && buffer.trim()) {
        const frame = parseSseBlock(buffer);
        buffer = "";
        if (frame && onFrame(frame) === false) {
          stopped = true;
        }
      }
      return !stopped;
    },
  };
}

/** Read a Fetch Response whose body is `text/event-stream`, invoking `onFrame` for each frame. */
export async function readSseStream(response, onFrame) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const parser = createSseParser(onFrame);

  while (true) {
    const { done, value } = await reader.read();
    if (done) {
      parser.feed(decoder.decode());
      parser.flush();
      break;
    }
    if (!parser.feed(decoder.decode(value, { stream: true }))) {
      if (typeof reader.cancel === "function") await reader.cancel().catch(() => {});
      break;
    }
  }
}
