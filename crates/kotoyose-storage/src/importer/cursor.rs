use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::HashSet;
fn varint(data: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let b = *data.get(*offset)?;
        *offset += 1;
        if shift == 63 && b > 1 {
            return None;
        }
        value |= u64::from(b & 127) << shift;
        if b < 128 {
            return Some(value);
        }
    }
    None
}
fn references(data: &[u8]) -> Option<Vec<(u64, String)>> {
    let mut offset = 0;
    let mut refs = vec![];
    while offset < data.len() {
        let key = varint(data, &mut offset)?;
        if key >> 3 == 0 {
            return None;
        }
        let wire = key & 7;
        let size = match wire {
            0 => {
                varint(data, &mut offset)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(varint(data, &mut offset)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let end = offset.checked_add(size)?;
        let bytes = data.get(offset..end)?;
        if wire == 2 && size == 32 {
            refs.push((key >> 3, hex::encode(bytes)));
        }
        offset = end;
    }
    Some(refs)
}
/// SQLite を読み取り専用で開き、root の参照順でメッセージを走査する。循環参照は一度だけ処理する。
pub fn parse_cursor(path: &Path) -> Result<Vec<ImportedTurn>> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='0'", [], |r| r.get(0))
        .optional()?;
    let Some(raw) = raw else { return Ok(vec![]) };
    let meta: Value =
        serde_json::from_slice(&hex::decode(&raw).unwrap_or_else(|_| raw.as_bytes().to_vec()))?;
    let id = meta["agentId"]
        .as_str()
        .or_else(|| path.parent()?.file_name()?.to_str())
        .unwrap_or("unknown");
    let title = normalized_title(meta["name"].as_str())
        .filter(|s| !["new agent", "new chat", "untitled"].contains(&s.to_lowercase().as_str()));
    let mut pending = meta["latestRootBlobId"]
        .as_str()
        .map(|s| vec![s.to_owned()])
        .unwrap_or_default();
    let root = pending.first().cloned();
    let mut visited = HashSet::new();
    let mut turns = vec![];
    let mut draft = None;
    while let Some(blob) = pending.pop() {
        if !visited.insert(blob.clone()) {
            continue;
        }
        let data: Option<Vec<u8>> = conn
            .query_row("SELECT data FROM blobs WHERE id=?1", [&blob], |r| r.get(0))
            .optional()?;
        let Some(data) = data else { continue };
        if !data.starts_with(b"{") {
            let mut refs =
                references(&data).ok_or(StorageError::Invalid("Cursor blob encoding"))?;
            if Some(&blob) == root.as_ref() {
                refs.sort_by_key(|(field, _)| *field != 13);
            }
            pending.extend(refs.into_iter().rev().map(|(_, id)| id));
            continue;
        }
        let message: Value = serde_json::from_slice(&data)?;
        let role = message["role"].as_str().unwrap_or("");
        let mut content = text(&message["content"]);
        if role == "user" {
            if message["providerOptions"]["cursor"]["isSummary"] == true
                || content.contains("<system_notification>")
            {
                continue;
            }
            if let Some((_, rest)) = content.split_once("<user_query>") {
                content = rest.split("</user_query>").next().unwrap_or("").into();
            }
            if content.is_empty() {
                continue;
            }
            finish(&mut turns, &mut draft);
            draft = Some(new_turn(
                "cursor",
                id,
                content,
                timestamp(&message["timestamp"]),
            ));
        } else if role == "assistant"
            && let Some(t) = &mut draft
        {
            append_response(t, content, timestamp(&message["timestamp"]));
            t.model = message["model"].as_str().unwrap_or("unknown").into();
        }
    }
    finish(&mut turns, &mut draft);
    for t in &mut turns {
        t.session_title = title.clone();
    }
    Ok(turns)
}
