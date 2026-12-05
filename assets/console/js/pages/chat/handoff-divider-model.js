const LEGACY_PREFIX = "Previous conversation:\n";

export function forkFields(fields, preview) {
  return { ...fields, handoff: {
    source_session: preview.source_conversation_key,
    source_provider: preview.source_provider,
    source_runtime_session_id: preview.source_runtime_session_id,
  } };
}

export function dividerModel(record) {
  if (record.kind === "rewind") {
    const count = record.turns_total;
    const countText = `${count} ${count === 1 ? "turn" : "turns"} ${record.mode === "handoff" ? "carried" : "kept"}`;
    const truncated = record.kept_truncated ? " · history truncated" : "";
    const label = `↺ Rewound from "${record.cut_preview}" · ${countText}${truncated}`;
    return { label, rewind: true, countText, preview: record.cut_preview, truncated: Boolean(record.kept_truncated), file: record.file ?? null, tail: record.tail ?? null };
  }
  const count = record.turns_included;
  const countText = `${count} ${count === 1 ? "turn" : "turns"} carried`;
  return {
    label: `${record.from} → ${record.to} · ${countText}`,
    from: record.from,
    to: record.to,
    countText,
    file: record.file ?? null,
    tail: record.tail ?? null,
  };
}

export function legacyHandoff(prompt, model) {
  if (!prompt?.startsWith(LEGACY_PREFIX)) return null;
  const body = prompt.slice(LEGACY_PREFIX.length);
  // 旧形式に終端マーカーはない。最後の空行を使うため、複数段落の依頼は正確に分離できない。
  const boundary = body.lastIndexOf("\n\n");
  const assistant = body.indexOf("\nAssistant: ");
  if (assistant < 0 || boundary <= assistant) return null;
  const tail = body.slice(0, boundary);
  return {
    prompt: body.slice(boundary + 2),
    record: {
      from: "Previous model",
      to: model || "Current model",
      turns_included: [...tail.matchAll(/^User: /gm)].length,
      tail,
    },
  };
}
