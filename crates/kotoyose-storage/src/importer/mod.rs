mod cursor;
use crate::error::{Result, StorageError};
use chrono::{DateTime, Utc};
pub use cursor::parse_cursor;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Read, path::Path, sync::LazyLock};
pub const MAX_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
static REDACTIONS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
    r"(?is)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----.*?(?:-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----|\z)",
    r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+",
    r"\b(?:sk-[A-Za-z0-9_-]+|kys_[A-Za-z0-9_-]+|ghp_[A-Za-z0-9]+|AKIA[A-Z0-9]{16})",
].iter().map(|p|Regex::new(p).expect("static redaction regex")).collect()
});
/// 認証情報と秘密鍵を置換する。通常の文章は保持する。
pub fn redact(text: &str) -> String {
    REDACTIONS.iter().fold(text.to_owned(), |text, re| {
        re.replace_all(&text, "[REDACTED]").into_owned()
    })
}
/// limit bytes を超える入力を拒否する。超過検出のため追加で 1 byte だけ読む。
pub fn read_bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(StorageError::Invalid("decompressed input exceeds limit"));
    }
    Ok(bytes)
}
/// zstd を最大 256 MiB まで展開する。破損・上限超過はエラー。
pub fn read_zstd(reader: impl Read) -> Result<Vec<u8>> {
    read_bounded(
        zstd::stream::read::Decoder::new(reader)?,
        MAX_DECOMPRESSED_BYTES,
    )
}
#[derive(Clone, Debug, Serialize, Deserialize)]
/// 各ツールの可視テキストを共通形式へ変換したターン。取り込み時に認証情報を伏せる。
pub struct ImportedTurn {
    pub source_kind: String,
    pub session_id: String,
    pub turn_index: usize,
    pub prompt: String,
    pub response: String,
    pub model: String,
    pub session_title: Option<String>,
    pub received_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub is_subagent: bool,
}
fn text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|b| {
                    matches!(
                        b["type"].as_str(),
                        Some("text" | "input_text" | "output_text")
                    )
                })
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default()
}
fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
}
fn lines(path: &Path) -> Result<Vec<Value>> {
    let file = std::fs::File::open(path)?;
    let bytes = if path.extension().is_some_and(|e| e == "zst") {
        read_zstd(file)?
    } else {
        read_bounded(file, MAX_DECOMPRESSED_BYTES)?
    };
    let input =
        std::str::from_utf8(&bytes).map_err(|_| StorageError::Invalid("transcript encoding"))?;
    input
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}
fn normalized_title(s: Option<&str>) -> Option<String> {
    s.map(|s| {
        redact(&s.split_whitespace().collect::<Vec<_>>().join(" "))
            .chars()
            .take(160)
            .collect::<String>()
    })
    .filter(|s| !s.is_empty())
}
fn finish(turns: &mut Vec<ImportedTurn>, draft: &mut Option<ImportedTurn>) {
    if let Some(mut turn) = draft.take() {
        turn.turn_index = turns.len();
        turns.push(turn);
    }
}
fn new_turn(source: &str, id: &str, prompt: String, stamp: Option<DateTime<Utc>>) -> ImportedTurn {
    let stamp = stamp.unwrap_or(DateTime::UNIX_EPOCH);
    ImportedTurn {
        source_kind: source.into(),
        session_id: id.into(),
        turn_index: 0,
        prompt: redact(&prompt),
        response: String::new(),
        model: "unknown".into(),
        session_title: None,
        received_at: stamp,
        completed_at: stamp,
        tokens_in: None,
        tokens_out: None,
        is_subagent: false,
    }
}
fn append_response(turn: &mut ImportedTurn, response: String, stamp: Option<DateTime<Utc>>) {
    if !response.is_empty() {
        if !turn.response.is_empty() {
            turn.response.push_str("\n\n");
        }
        turn.response.push_str(&redact(&response));
    }
    if let Some(stamp) = stamp {
        turn.completed_at = stamp;
    }
}
/// Claude JSONL を読み、custom-title > ai-title > summary の順でタイトルを選ぶ。
pub fn parse_claude(path: &Path) -> Result<Vec<ImportedTurn>> {
    let mut turns = vec![];
    let mut draft = None;
    let mut title = None;
    let mut priority = 0;
    let fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    for line in lines(path)? {
        let kind = line["type"].as_str().unwrap_or("");
        let (rank, field) = match kind {
            "custom-title" => (3, "customTitle"),
            "ai-title" => (2, "aiTitle"),
            "summary" => (1, "summary"),
            _ => (0, ""),
        };
        if rank > 0
            && rank >= priority
            && let Some(t) = normalized_title(line[field].as_str().or(line["title"].as_str()))
        {
            title = Some(t);
            priority = rank;
        }
        if line["isMeta"] == true || line["isSidechain"] == true {
            continue;
        }
        let message = &line["message"];
        let content = text(&message["content"]);
        let stamp = timestamp(&line["timestamp"]);
        if kind == "user"
            && !content.is_empty()
            && !["<task-notification>", "<teammate-message"]
                .iter()
                .any(|prefix| content.trim_start().starts_with(prefix))
        {
            finish(&mut turns, &mut draft);
            draft = Some(new_turn(
                "claude",
                line["sessionId"].as_str().unwrap_or(fallback),
                content,
                stamp,
            ));
        } else if kind == "assistant"
            && let Some(t) = &mut draft
        {
            append_response(t, content, stamp);
            if let Some(model) = message["model"].as_str().filter(|s| *s != "<synthetic>") {
                t.model = model.into();
            }
            t.tokens_in = message["usage"]["input_tokens"].as_i64().or(t.tokens_in);
            t.tokens_out = message["usage"]["output_tokens"].as_i64().or(t.tokens_out);
        }
    }
    finish(&mut turns, &mut draft);
    for t in &mut turns {
        t.session_title = title.clone();
    }
    Ok(turns)
}
/// Codex JSONL / zstd と祖先ディレクトリの session_index.jsonl を読む。
pub fn parse_codex(path: &Path) -> Result<Vec<ImportedTurn>> {
    let mut id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned();
    let mut subagent = false;
    let mut turns = vec![];
    let mut draft = None;
    let mut model = "unknown".to_owned();
    for line in lines(path)? {
        let p = &line["payload"];
        let kind = line["type"].as_str().unwrap_or("");
        let stamp = timestamp(&line["timestamp"]);
        if kind == "session_meta" {
            id = p["id"]
                .as_str()
                .or(p["session_id"].as_str())
                .unwrap_or(&id)
                .into();
            subagent = p["source"] == "subagent"
                || p["source"].get("subagent").is_some()
                || p["parent_thread_id"].is_string();
            continue;
        }
        if kind == "turn_context" {
            model = p["model"].as_str().unwrap_or(&model).into();
            continue;
        }
        let (role, content) = match (kind, p["type"].as_str()) {
            ("response_item", Some("message")) => {
                (p["role"].as_str().unwrap_or(""), text(&p["content"]))
            }
            ("event_msg", Some("user_message")) => ("user", text(&p["message"])),
            ("event_msg", Some("agent_message")) => ("assistant", text(&p["message"])),
            _ => ("", String::new()),
        };
        if role == "user"
            && !content.is_empty()
            && ![
                "# AGENTS.md instructions",
                "<environment_context>",
                "<INSTRUCTIONS>",
                "<permissions instructions>",
                "<skill>",
            ]
            .iter()
            .any(|prefix| content.trim_start().starts_with(prefix))
        {
            if draft.as_ref().is_some_and(|t: &ImportedTurn| {
                t.prompt == redact(&content) && t.response.is_empty()
            }) {
                continue;
            }
            finish(&mut turns, &mut draft);
            let mut t = new_turn("codex", &id, content, stamp);
            t.model = model.clone();
            t.is_subagent = subagent;
            draft = Some(t);
        } else if role == "assistant"
            && let Some(t) = &mut draft
        {
            let response = redact(&content);
            if !t.response.ends_with(&response) {
                append_response(t, content, stamp);
            }
        }
        if kind == "token_usage_record"
            && let Some(t) = &mut draft
        {
            t.tokens_in =
                Some(t.tokens_in.unwrap_or(0) + p["usage"]["input_tokens"].as_i64().unwrap_or(0));
            t.tokens_out =
                Some(t.tokens_out.unwrap_or(0) + p["usage"]["output_tokens"].as_i64().unwrap_or(0));
        }
        if kind == "event_msg" && p["type"] == "task_complete" {
            if let Some(t) = &mut draft
                && t.response.is_empty()
            {
                append_response(t, text(&p["last_agent_message"]), stamp);
            }
            finish(&mut turns, &mut draft);
        }
    }
    finish(&mut turns, &mut draft);
    let mut title = None;
    for parent in path.ancestors().skip(1).take(6) {
        let index = parent.join("session_index.jsonl");
        if index.is_file() {
            for row in lines(&index)? {
                if row["id"] == id {
                    title = normalized_title(row["thread_name"].as_str());
                }
            }
            break;
        }
    }
    for t in &mut turns {
        t.session_title = title.clone();
    }
    Ok(turns)
}
/// Grok の履歴と同じディレクトリの summary.json を読む。
pub fn parse_grok(path: &Path) -> Result<Vec<ImportedTurn>> {
    let parent = path
        .parent()
        .ok_or(StorageError::Invalid("transcript path"))?;
    let summary_path = parent.join("summary.json");
    let summary: Value = if summary_path.exists() {
        serde_json::from_slice(&std::fs::read(summary_path)?)?
    } else {
        Value::Null
    };
    let id = summary["info"]["id"]
        .as_str()
        .or_else(|| parent.file_name().and_then(|s| s.to_str()))
        .unwrap_or("unknown");
    let title = normalized_title(summary["generated_title"].as_str());
    let mut turns = vec![];
    let mut draft = None;
    for line in lines(path)? {
        let kind = line["type"].as_str().unwrap_or("");
        let content = text(&line["content"]);
        let stamp = timestamp(&line["timestamp"]);
        if kind == "user" && line["synthetic_reason"].is_null() && !content.is_empty() {
            finish(&mut turns, &mut draft);
            draft = Some(new_turn(
                "grok",
                id,
                content,
                stamp.or(timestamp(&summary["created_at"])),
            ));
        } else if kind == "assistant"
            && let Some(t) = &mut draft
        {
            append_response(t, content, stamp);
            t.model = line["model_id"]
                .as_str()
                .or(summary["current_model_id"].as_str())
                .unwrap_or("unknown")
                .into();
        }
    }
    finish(&mut turns, &mut draft);
    for t in &mut turns {
        t.session_title = title.clone();
    }
    Ok(turns)
}
