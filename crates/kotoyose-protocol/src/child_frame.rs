//! Host と Child が共有する長さ接頭辞付き JSON フレーム。
//!
//! 上限は `child-app` の `frame.rs` に合わせる。本文が 1 MiB を超えてよいのは、
//! `kind == "turn"` かつ `payload.skill_folders` が配列のときだけで、その上限は 2 MiB。

use bytes::{Bytes, BytesMut};
use kotoyose_domain::TurnEvent;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

/// 通常レコードの上限。child-app の `MAX_RECORD`。
pub const MAX_RECORD: usize = 1024 * 1024;
/// skill folder 付き turn の上限。child-app の `MAX_SKILL_TURN_RECORD`。
pub const MAX_SKILL_TURN_RECORD: usize = 2 * MAX_RECORD;
/// skill のファイルツリーを `skill_folders` で受け取り、Child 側で展開できることを示す hello の機能名。
///
/// これを広告した Child にだけ、turn の `skill_folders` (`[{name, description?, files: {path: content}}]`) と
/// `skills_mode` (`"index"` / `"inline"`) を送る。広告しない Child には従来の `skills` (`[{name, text}]`) を送る。
pub const SKILL_FOLDERS_FEATURE: &str = "skill-folders/1";
/// フォルダ一覧・作成 (`folder_list` / `folder_create`) に応答できることを示す hello の機能名。
///
/// これを広告した Child にだけ folder 系フレームを送る。
pub const FOLDERS_FEATURE: &str = "folders/1";
/// Child のホーム配下を一覧できることを示す hello feature。
pub const HOME_FOLDERS_FEATURE: &str = "home-folders/1";
/// `skill_folders` に使える JSON の上限。通常レコード分を他の項目に残す。
pub const MAX_SKILL_FOLDERS_BYTES: usize = MAX_SKILL_TURN_RECORD - MAX_RECORD;
/// skill をダイジェスト指定で Child のキャッシュへ送り、turn では `skill_refs` で参照できることを示す hello の機能名。
///
/// これを広告した Child にだけ `skill_have` / `skill_put` を送り、turn に `skill_folders` ではなく
/// `skill_refs` (`[{name, digest, description?}]`) と `skills_mode` を付ける。
pub const SKILL_CACHE_FEATURE: &str = "skill-cache/1";
/// `skill_put` 1 フレームが運ぶ生バイト数の上限。base64 で約 683 KiB になり、通常レコード (1 MiB) に収まる。
pub const SKILL_PUT_CHUNK_BYTES: usize = 512 * 1024;
/// 1 回の転送のチャンク数の上限。Child はこれを超える seq を拒否する。
pub const MAX_SKILL_PUT_CHUNKS: u32 = 1024;
/// 1 回の転送 (直列化した skill ツリー JSON) の上限バイト数。
pub const MAX_SKILL_TRANSFER_BYTES: usize = SKILL_PUT_CHUNK_BYTES * MAX_SKILL_PUT_CHUNKS as usize;
/// `skill_have` 1 回に載せられるダイジェスト数の上限。
pub const MAX_SKILL_HAVE_DIGESTS: usize = 64;
/// stream 番号の上限。0 は制御、1 は IPC。
pub const MAX_STREAM: u64 = 1_000_000_000;
/// child-app の IPC stream。
pub const IPC: u64 = 1;

/// フレームの拒否理由。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("invalid frame length")]
    Length,
    #[error("invalid frame")]
    Frame,
    #[error("invalid frame payload")]
    Payload,
    #[error("frame is not json")]
    Json,
}

/// 長さ接頭辞を外した 1 フレーム。`payload` が無いときは空オブジェクト。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub stream: u64,
    pub kind: String,
    pub payload: Value,
}

/// 4 byte のビッグエンディアン長と JSON 本文を書く。
pub fn encode_frame(stream: u64, kind: &str, payload: &Value) -> Result<Bytes, FrameError> {
    if stream > MAX_STREAM || kind.is_empty() {
        return Err(FrameError::Frame);
    }
    if !payload.is_object() {
        return Err(FrameError::Payload);
    }
    let body = serde_json::to_vec(&EncodedFrame {
        stream,
        kind,
        payload,
    })
    .map_err(|_| FrameError::Json)?;
    check_body_len(kind, payload, body.len(), FrameDirection::ToChild)?;
    let len = u32::try_from(body.len()).map_err(|_| FrameError::Length)?;
    let mut buffer = BytesMut::with_capacity(4 + body.len());
    buffer.extend_from_slice(&len.to_be_bytes());
    buffer.extend_from_slice(&body);
    Ok(buffer.freeze())
}

/// 1 レコード全体を読む。長さと本文が一致しないバッファは拒否する。
pub fn decode_frame(bytes: &[u8]) -> Result<Frame, FrameError> {
    decode(bytes, FrameDirection::ToHost)
}

pub fn decode_host_frame(bytes: &[u8]) -> Result<Frame, FrameError> {
    decode(bytes, FrameDirection::ToChild)
}

#[derive(Clone, Copy)]
enum FrameDirection {
    ToHost,
    ToChild,
}

fn decode(bytes: &[u8], direction: FrameDirection) -> Result<Frame, FrameError> {
    if bytes.len() < 4 {
        return Err(FrameError::Length);
    }
    let len = u32::from_be_bytes(bytes[..4].try_into().expect("4 byte prefix")) as usize;
    if !(1..=direction.max_record()).contains(&len) || bytes.len() != 4 + len {
        return Err(FrameError::Length);
    }
    let text = std::str::from_utf8(&bytes[4..]).map_err(|_| FrameError::Json)?;
    let body: Value = serde_json::from_str(text).map_err(|_| FrameError::Json)?;
    let object = body.as_object().ok_or(FrameError::Frame)?;
    let stream = json_u64(object.get("stream")).ok_or(FrameError::Frame)?;
    if stream > MAX_STREAM {
        return Err(FrameError::Frame);
    }
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|kind| !kind.is_empty())
        .ok_or(FrameError::Frame)?;
    let payload = match object.get("payload") {
        None => Value::Object(Map::new()),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return Err(FrameError::Payload),
    };
    check_body_len(kind, &payload, text.len(), direction)?;
    Ok(Frame {
        stream,
        kind: kind.to_owned(),
        payload,
    })
}

impl FrameDirection {
    fn max_record(self) -> usize {
        match self {
            Self::ToHost => crate::delegation_relay::MAX_RELAY_RECORD,
            Self::ToChild => crate::handoff::MAX_WRITE_RECORD,
        }
    }
}

fn check_body_len(
    kind: &str,
    payload: &Value,
    len: usize,
    direction: FrameDirection,
) -> Result<(), FrameError> {
    let limit = if kind == crate::handoff::WRITE && matches!(direction, FrameDirection::ToChild) {
        crate::handoff::MAX_WRITE_RECORD
    } else if crate::delegation_relay::carries_body(kind) {
        crate::delegation_relay::MAX_RELAY_RECORD
    } else if kind == "turn" && payload.get("skill_folders").is_some_and(Value::is_array) {
        MAX_SKILL_TURN_RECORD
    } else {
        MAX_RECORD
    };
    if (1..=limit).contains(&len) {
        Ok(())
    } else {
        Err(FrameError::Length)
    }
}

fn json_u64(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_number()?;
    if number.is_u64() {
        number.as_u64()
    } else {
        None
    }
}

#[derive(Serialize)]
struct EncodedFrame<'a> {
    stream: u64,
    kind: &'a str,
    payload: &'a Value,
}

/// Child の hello。未知のフィールドは `extra` に残す。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildHello {
    pub protocol: u64,
    pub version: String,
    pub platform: String,
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    #[serde(default)]
    pub adapters: Vec<Value>,
    #[serde(default)]
    pub mcp: Vec<Value>,
    #[serde(default)]
    pub quota_providers: Vec<String>,
    #[serde(default, flatten)]
    pub extra: Map<String, Value>,
}

/// Host が turn stream に送る開始 payload。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnStartRequest {
    pub alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub prompt: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_folders: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_sha256: Option<String>,
    #[serde(default, flatten)]
    pub extra: Map<String, Value>,
}

/// `event` フレームの payload。中身はドメインの `TurnEvent`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TurnEventPayload(pub TurnEvent);

/// turn の `result` payload。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnDonePayload {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_session_id: Option<String>,
    /// CLI が返すターン位置。対応していない Child やドライバーでは省略する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_turn_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
}

/// `cancel` の空 payload。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCancelPayload {}

/// `status` の要求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusRequest {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// Child と Host が交換するログイン状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    LoggedIn,
    LoggedOut,
    LoginRequired,
    Unknown,
}

/// `status_result`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResult {
    pub state: LoginState,
}

/// `quota` の要求。`command` は child が pin と突き合わせる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaRequest {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub command: Vec<String>,
}

/// 残量ウィンドウ 1 件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub window: String,
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// `quota_result`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaResult {
    pub auth: String,
    pub quota: Vec<QuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// カタログの 1 宣言。`document` は検証前の原文、`sha256` はそのバイト列のダイジェスト。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOffer {
    pub id: String,
    pub sha256: String,
    pub document: String,
}

/// `session_collect` の要求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCollectRequest {
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub max_files: u32,
    pub max_turns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_files: Option<Value>,
}

/// 秘匿化済みの 1 ファイル分。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCollectBatch {
    pub source_kind: String,
    pub source_path_hash: String,
    pub file_mtime_ns: i64,
    pub file_size: u64,
    pub turns: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_skipped_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_index: Option<i64>,
}

/// 収集の統計。`child_origin_hint` は child の方針から足される。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCollectDone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_origin_hint: Option<String>,
    pub files_scanned: u64,
    pub files_skipped_unchanged: u64,
    pub turns_skipped_since: u64,
    pub redactions_count: u64,
    pub truncations_count: u64,
    pub errors: Vec<String>,
}

/// folder 系フレームの kind。
pub mod folder_kinds {
    pub const LIST: &str = "folder_list";
    pub const LIST_RESULT: &str = "folder_list_result";
    pub const LIST_ERROR: &str = "folder_list_error";
    pub const LIST_CANCEL: &str = "folder_list_cancel";
    pub const CREATE: &str = "folder_create";
    pub const CREATE_RESULT: &str = "folder_create_result";
    pub const CREATE_ERROR: &str = "folder_create_error";
    pub const CREATE_CANCEL: &str = "folder_create_cancel";
}

/// Child のホーム配下を一覧するフレームの種別。
pub mod home_folder_kinds {
    pub const LIST: &str = "home_folder_list";
    pub const LIST_RESULT: &str = "home_folder_list_result";
    pub const LIST_ERROR: &str = "home_folder_list_error";
    pub const LIST_CANCEL: &str = "home_folder_list_cancel";
}

/// Child のホーム配下を一覧する要求。`path` を省略するとホーム直下を返す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeFolderListRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `folder_list` の要求。`path` が無ければ `roots` 自体を返す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderListRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub roots: Vec<String>,
}

/// 一覧の 1 ディレクトリ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
}

/// `folder_list_result`。`parent` は root の内側にあるときだけ返す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderListResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub directories: Vec<FolderEntry>,
    pub truncated: bool,
}

/// `folder_create` の要求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderCreateRequest {
    pub path: String,
    pub roots: Vec<String>,
}

/// `folder_create_result`。既に在れば `created` は false。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderCreateResult {
    pub path: String,
    pub created: bool,
}

/// フォルダ操作の拒否理由の種類。文面に頼らず判定するための構造化された値。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderErrorReason {
    OutsideRoots,
    NotFound,
    Invalid,
    Disabled,
}

/// `folder_list_error` / `folder_create_error` の payload。`reason` は新しい Child だけが付ける。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderErrorPayload {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FolderErrorReason>,
}

/// skill キャッシュ系フレームの kind。
pub mod skill_kinds {
    pub const HAVE: &str = "skill_have";
    pub const HAVE_RESULT: &str = "skill_have_result";
    pub const HAVE_ERROR: &str = "skill_have_error";
    pub const HAVE_CANCEL: &str = "skill_have_cancel";
    pub const PUT: &str = "skill_put";
    pub const PUT_RESULT: &str = "skill_put_result";
    pub const PUT_ERROR: &str = "skill_put_error";
    pub const PUT_CANCEL: &str = "skill_put_cancel";
}

/// skill のダイジェスト (内容ハッシュ) の形。小文字 16 進 32 桁。
pub fn valid_skill_digest(digest: &str) -> bool {
    digest.len() == 32
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// turn が参照する、Child のキャッシュ済み skill。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRef {
    pub name: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `skill_have` の要求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillHaveRequest {
    pub digests: Vec<String>,
}

/// `skill_have_result`。キャッシュに無いダイジェストだけを返す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillHaveResult {
    pub missing: Vec<String>,
}

/// `skill_put` の拒否理由。文面にパスや内容は含めない。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SkillPutError {
    #[error("invalid skill digest")]
    Digest,
    #[error("skill chunk sequence is out of range")]
    Sequence,
    #[error("skill chunk is not valid base64")]
    Encoding,
    #[error("skill chunk is empty or larger than the chunk limit")]
    Size,
    #[error("skill transfer is larger than the transfer limit")]
    Transfer,
}

/// 直列化した skill ツリー JSON の 1 チャンク。同じ stream の 1 要求につき 1 チャンクを送り、Child が 1 件ずつ応答する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPutRequest {
    pub digest: String,
    /// 0 から連続するチャンク番号。
    pub seq: u32,
    /// 最後のチャンクなら true。
    pub last: bool,
    /// 生バイトの標準 base64。
    pub data: String,
}

impl SkillPutRequest {
    /// 形を検証して生バイトを返す。Child が受信時に必ず通す。
    pub fn decode(&self) -> Result<Vec<u8>, SkillPutError> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        if !valid_skill_digest(&self.digest) {
            return Err(SkillPutError::Digest);
        }
        if self.seq >= MAX_SKILL_PUT_CHUNKS {
            return Err(SkillPutError::Sequence);
        }
        // 復号前に長さで弾き、巨大な文字列から大きな確保をしない。
        if self.data.is_empty() || self.data.len() > SKILL_PUT_CHUNK_BYTES.div_ceil(3) * 4 {
            return Err(SkillPutError::Size);
        }
        let bytes = STANDARD
            .decode(&self.data)
            .map_err(|_| SkillPutError::Encoding)?;
        if bytes.is_empty() || bytes.len() > SKILL_PUT_CHUNK_BYTES {
            return Err(SkillPutError::Size);
        }
        Ok(bytes)
    }
}

/// 直列化した skill ツリーを `skill_put` のチャンクに分ける。空・上限超過は拒否する。
pub fn split_skill_transfer(
    digest: &str,
    bytes: &[u8],
) -> Result<Vec<SkillPutRequest>, SkillPutError> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if !valid_skill_digest(digest) {
        return Err(SkillPutError::Digest);
    }
    if bytes.is_empty() {
        return Err(SkillPutError::Size);
    }
    if bytes.len() > MAX_SKILL_TRANSFER_BYTES {
        return Err(SkillPutError::Transfer);
    }
    let chunks = bytes.chunks(SKILL_PUT_CHUNK_BYTES);
    let count = chunks.len();
    Ok(chunks
        .enumerate()
        .map(|(seq, chunk)| SkillPutRequest {
            digest: digest.to_owned(),
            seq: seq as u32,
            last: seq + 1 == count,
            data: STANDARD.encode(chunk),
        })
        .collect())
}

/// `skill_put_result`。`complete` はツリー全体を検証してキャッシュへ保存し終えたときだけ true。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPutResult {
    pub digest: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u32>,
    #[serde(default)]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 委譲用の Git worktree を扱える Child の hello 機能名。
pub const WORKTREE_FEATURE: &str = "worktree/1";

pub mod worktree_kinds {
    pub const CREATE: &str = "worktree_create";
    pub const CREATE_CANCEL: &str = "worktree_create_cancel";
    pub const CREATE_RESULT: &str = "worktree_create_result";
    pub const CREATE_ERROR: &str = "worktree_create_error";
    pub const FINISH: &str = "worktree_finish";
    pub const FINISH_RESULT: &str = "worktree_finish_result";
    pub const FINISH_ERROR: &str = "worktree_finish_error";
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorktreeCreate {
    /// 省略時は Child の既定の作業フォルダ。
    pub cwd: Option<String>,
    pub task_id: String,
    /// Host の place roots。Child は自身の許可範囲との交差を使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorktreeFinish {
    pub path: std::path::PathBuf,
    pub branch: String,
    pub base: String,
}

#[cfg(test)]
#[test]
fn login_state_round_trips_wire_strings() {
    for (state, wire) in [
        (LoginState::LoggedIn, "logged_in"),
        (LoginState::LoggedOut, "logged_out"),
        (LoginState::LoginRequired, "login_required"),
        (LoginState::Unknown, "unknown"),
    ] {
        let wire = serde_json::json!(wire);
        assert_eq!(serde_json::to_value(state).unwrap(), wire);
        assert_eq!(serde_json::from_value::<LoginState>(wire).unwrap(), state);
    }
}
