use kotoyose_domain::TurnEvent;
use kotoyose_protocol::{Frame, TurnDonePayload, TurnStartRequest};
use kotoyose_runtime::{RuntimeError, TurnApprovals, TurnStream};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
struct Control {
    reply: oneshot::Sender<(String, Value)>,
    batches: Vec<Value>,
}

struct TurnMailbox {
    tx: mpsc::Sender<TurnEvent>,
    has_text: bool,
}
/// hello で通知された Child の実行環境。未通知の配列は空にする。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct ChildHelloInfo {
    pub platform: Option<String>,
    pub features: Vec<String>,
    pub providers: Vec<Value>,
    pub workspace_roots: Vec<String>,
}
struct Child {
    info: Option<ChildHelloInfo>,
    id: String,
    outbox: mpsc::Sender<Frame>,
}
/// 接続中の Child と turn の配送を管理する。全登録はプロセス内限定。
#[derive(Default)]
pub struct ChildHub {
    children: Mutex<HashMap<String, Child>>,
    turns: Mutex<HashMap<(String, u64), TurnMailbox>>,
    codes: Mutex<HashMap<String, (String, Instant)>>,
    next: std::sync::atomic::AtomicU64,
    controls: Mutex<HashMap<(String, u64), Control>>,
}
impl ChildHub {
    /// 同名接続を置き換え、古い接続の切断から守る世代 ID を返す。
    pub fn register_child(&self, name: &str, outbox: mpsc::Sender<Frame>) -> String {
        self.register_child_with_info(name, outbox, None)
    }
    /// hello 情報を接続世代と一緒に保存する。再登録時は古い情報も置き換える。
    pub fn register_child_with_info(
        &self,
        name: &str,
        outbox: mpsc::Sender<Frame>,
        info: Option<ChildHelloInfo>,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.children.lock().expect("children").insert(
            name.into(),
            Child {
                info,
                id: id.clone(),
                outbox,
            },
        );
        self.turns
            .lock()
            .expect("turns")
            .retain(|(child, _), _| child != name);
        self.controls
            .lock()
            .expect("controls")
            .retain(|(child, _), _| child != name);
        id
    }
    /// 接続中の Child の hello 情報を返す。未接続・未通知は None。
    pub fn child_info(&self, name: &str) -> Option<ChildHelloInfo> {
        self.children
            .lock()
            .expect("children")
            .get(name)
            .and_then(|child| child.info.clone())
    }

    /// 古い WebSocket から新しい接続の turn に書き込めないよう世代を確認する。
    pub fn is_current(&self, name: &str, id: &str) -> bool {
        self.children
            .lock()
            .expect("children")
            .get(name)
            .is_some_and(|child| child.id == id)
    }

    /// 世代 ID が現在の接続と一致するときだけ切断する。
    pub fn disconnect(&self, name: &str, id: &str) {
        let mut children = self.children.lock().expect("children");
        if children.get(name).is_some_and(|c| c.id == id) {
            children.remove(name);
            self.controls
                .lock()
                .expect("controls")
                .retain(|(child, _), _| child != name);
            self.turns
                .lock()
                .expect("turns")
                .retain(|(child, _), _| child != name);
        }
    }
    /// 管理者による削除。進行中の turn も終了させる。
    pub fn remove(&self, name: &str) {
        let mut children = self.children.lock().expect("children");
        children.remove(name);
        self.controls
            .lock()
            .expect("controls")
            .retain(|(child, _), _| child != name);
        self.turns
            .lock()
            .expect("turns")
            .retain(|(c, _), _| c != name);
    }
    /// 接続中の Child 名のスナップショットを返す。
    pub fn names(&self) -> Vec<String> {
        self.children
            .lock()
            .expect("children")
            .keys()
            .cloned()
            .collect()
    }
    /// TTL 付きの一度限りのコードを発行する。
    pub fn issue_enrollment(&self, name: String, ttl: Duration) -> String {
        let code = uuid::Uuid::new_v4().to_string();
        let mut codes = self.codes.lock().expect("codes");
        codes.retain(|_, (_, expiry)| *expiry > Instant::now());
        codes.insert(code.clone(), (name, Instant::now() + ttl));
        code
    }
    /// 有効なコードを消費して Child 名を返す。期限切れや再使用は None。
    pub fn verify_enrollment(&self, code: &str) -> Option<String> {
        self.codes
            .lock()
            .expect("codes")
            .remove(code)
            .filter(|(_, until)| *until > Instant::now())
            .map(|(name, _)| name)
    }
    /// 接続中の Child へ配送する。未接続や切断時は失敗する。
    pub async fn send(&self, name: &str, frame: Frame) -> Result<(), RuntimeError> {
        let tx = self
            .children
            .lock()
            .expect("children")
            .get(name)
            .map(|c| c.outbox.clone())
            .ok_or(RuntimeError::CapacityExhausted)?;
        tx.send(frame).await.map_err(|_| RuntimeError::Cancelled)
    }
    /// 管理要求を送り、対応する result/done を最大 30 秒待つ。collect は batch も返す。
    pub async fn request_control(
        self: &Arc<Self>,
        name: &str,
        kind: &str,
        payload: Value,
    ) -> Result<Value, RuntimeError> {
        self.request_control_typed(name, kind, payload, Duration::from_secs(30), None)
            .await
            .map(|(_, payload)| payload)
    }

    /// 終端フレームの種別と payload を返す。error フレームも即座に完了する。
    /// collect の batch は request_control と同じ形式にまとめる。
    /// timeout 時は指定された cancel_kind を同じ stream へ best-effort で送信する。
    pub async fn request_control_typed(
        self: &Arc<Self>,
        name: &str,
        kind: &str,
        payload: Value,
        timeout: Duration,
        cancel_kind: Option<&str>,
    ) -> Result<(String, Value), RuntimeError> {
        let stream = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 2;
        if stream > kotoyose_protocol::MAX_STREAM {
            return Err(RuntimeError::CapacityExhausted);
        }
        let (tx, rx) = oneshot::channel();
        self.controls.lock().expect("controls").insert(
            (name.into(), stream),
            Control {
                reply: tx,
                batches: Vec::new(),
            },
        );
        let _guard = ControlGuard {
            hub: self.clone(),
            name: name.into(),
            stream,
        };
        self.send(
            name,
            Frame {
                stream,
                kind: kind.into(),
                payload,
            },
        )
        .await?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(reply) => reply.map_err(|_| RuntimeError::Cancelled),
            Err(_) => {
                if let Some(cancel) = cancel_kind
                    && let Some(child) = self.children.lock().expect("children").get(name)
                {
                    let _ = child.outbox.try_send(Frame {
                        stream,
                        kind: cancel.into(),
                        payload: json!({}),
                    });
                }
                Err(RuntimeError::Timeout)
            }
        }
    }

    /// turn を開始する。返された stream の破棄で Child に cancel を送る。
    pub async fn dispatch_turn(
        self: &Arc<Self>,
        name: &str,
        request: TurnStartRequest,
    ) -> Result<TurnStream, RuntimeError> {
        self.dispatch_turn_with_approvals(name, request, None).await
    }

    /// Child の承認 ID を所有者に束縛した registry の ID に置き換える。
    /// turn を開始する。返された stream の破棄で Child に cancel を送る。
    pub async fn dispatch_turn_with_approvals(
        self: &Arc<Self>,
        name: &str,
        request: TurnStartRequest,
        approvals: Option<Arc<TurnApprovals>>,
    ) -> Result<TurnStream, RuntimeError> {
        let stream = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 2;
        if stream > kotoyose_protocol::MAX_STREAM {
            return Err(RuntimeError::CapacityExhausted);
        }
        let (tx, mut rx) = mpsc::channel(64);
        self.turns.lock().expect("turns").insert(
            (name.into(), stream),
            TurnMailbox {
                tx,
                has_text: false,
            },
        );
        let guard = TurnGuard {
            hub: self.clone(),
            name: name.into(),
            stream,
        };
        self.send(
            name,
            Frame {
                stream,
                kind: "turn".into(),
                payload: serde_json::to_value(request)?,
            },
        )
        .await?;
        Ok(Box::pin(async_stream::stream! {
            let guard = guard;
            while let Some(event) = rx.recv().await {
                let done = matches!(event, TurnEvent::Done {..} | TurnEvent::Error {..});
                if let TurnEvent::PermissionRequest { request_id, tool_call_id, title, tool_kind } = &event {
                    let decision = if let Some(approvals) = &approvals {
                        match approvals.request(tool_call_id, title, tool_kind) {
                            Ok((local_event, pending)) => {
                                yield local_event;
                                pending.wait().await.unwrap_or(kotoyose_domain::ApprovalDecision::RejectOnce)
                            }
                            Err(_) => kotoyose_domain::ApprovalDecision::RejectOnce,
                        }
                    } else { kotoyose_domain::ApprovalDecision::RejectOnce };
                    if guard.hub.send(&guard.name, Frame { stream, kind: "permission_response".into(), payload: serde_json::json!({"request_id":request_id,"decision":decision}) }).await.is_err() { break; }
                } else { yield event; }
                if done { break; }
            }
        }))
    }
    /// 認証済み Child のイベントだけを対応する turn に配送する。
    pub async fn handle_incoming_frame(
        &self,
        name: &str,
        frame: Frame,
    ) -> Result<(), RuntimeError> {
        {
            let key = (name.to_owned(), frame.stream);
            let mut controls = self.controls.lock().expect("controls");
            if let Some(control) = controls.get_mut(&key) {
                match frame.kind.as_str() {
                    "session_collect_batch" => {
                        control.batches.push(frame.payload);
                        return Ok(());
                    }
                    "status_result"
                    | "status_error"
                    | "quota_result"
                    | "quota_error"
                    | "session_collect_done"
                    | "session_collect_error"
                    | "result"
                    | "done"
                    | "error" => {
                        if let Some(control) = controls.remove(&key) {
                            let response = if control.batches.is_empty() {
                                frame.payload
                            } else {
                                json!({"result":frame.payload,"batches":control.batches})
                            };
                            let _ = control.reply.send((frame.kind, response));
                        }
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
        if frame.kind == "hello" {
            let hello: kotoyose_protocol::ChildHello = serde_json::from_value(frame.payload)?;
            if hello.protocol != 1 {
                return Err(RuntimeError::ProtocolError(
                    "unsupported child protocol".into(),
                ));
            }
            return self
                .send(
                    name,
                    Frame {
                        stream: 0,
                        kind: "hello_ok".into(),
                        payload: serde_json::json!({"generation":1,"heartbeat_interval":15}),
                    },
                )
                .await;
        }
        if frame.kind == "heartbeat" {
            return self
                .send(
                    name,
                    Frame {
                        stream: 0,
                        kind: "heartbeat_ok".into(),
                        payload: serde_json::json!({}),
                    },
                )
                .await;
        }
        let (tx, has_text) = {
            let mut turns = self.turns.lock().expect("turns");
            let Some(mailbox) = turns.get_mut(&(name.into(), frame.stream)) else {
                return Ok(());
            };
            let had_text = mailbox.has_text;
            if frame.kind == "delta" {
                mailbox.has_text = true;
            }
            (mailbox.tx.clone(), had_text)
        };
        let parsed: Result<Option<TurnEvent>, RuntimeError> = async {
            let event = match frame.kind.as_str() {
                "error" if frame.payload.get("type").is_none() => TurnEvent::Error {
                    code: frame.payload["code"]
                        .as_str()
                        .unwrap_or("child_error")
                        .into(),
                    message: frame.payload["message"]
                        .as_str()
                        .unwrap_or("child turn failed")
                        .into(),
                    retryable: frame.payload["retryable"].as_bool().unwrap_or(false),
                },
                "event" if frame.payload.get("type").is_none() => {
                    let p = &frame.payload;
                    let text = |key: &str| p[key].as_str().unwrap_or("").to_owned();
                    let tool_id = || {
                        p["payload"]["tool_use_id"]
                            .as_str()
                            .or_else(|| p["tool_call_id"].as_str())
                            .unwrap_or("")
                            .to_owned()
                    };
                    match p["kind"].as_str() {
                        Some("thinking") => TurnEvent::ThinkingDelta {
                            text: text("summary"),
                        },
                        Some("tool_use") => TurnEvent::ToolCall {
                            id: tool_id(),
                            name: text("tool_name"),
                            kind: text("tool_kind"),
                            title: text("summary"),
                            status: "running".into(),
                        },
                        Some("tool_result") => TurnEvent::ToolResult {
                            id: tool_id(),
                            is_error: p["payload"]["is_error"].as_bool().unwrap_or(false),
                            summary: text("summary"),
                        },
                        _ => return Ok(None),
                    }
                }
                "event" | "turn_event" | "permission_request" | "tool_call" | "error" => {
                    serde_json::from_value(frame.payload)?
                }
                "delta" => TurnEvent::TextDelta {
                    text: frame.payload["text"]
                        .as_str()
                        .ok_or_else(|| RuntimeError::ProtocolError("missing delta text".into()))?
                        .into(),
                },
                "result" => {
                    let result: TurnDonePayload = serde_json::from_value(frame.payload)?;
                    if !has_text && !result.text.is_empty() {
                        tx.send(TurnEvent::TextDelta { text: result.text })
                            .await
                            .map_err(|_| RuntimeError::Cancelled)?;
                    }
                    if let Some(usage) = result.usage {
                        tx.send(TurnEvent::Usage {
                            prompt_tokens: usage["prompt_tokens"].as_u64().unwrap_or(0),
                            completion_tokens: usage["completion_tokens"].as_u64().unwrap_or(0),
                            cache_read_tokens: usage["cache_read_tokens"].as_u64().unwrap_or(0),
                            cache_write_tokens: usage["cache_write_tokens"].as_u64().unwrap_or(0),
                            cost_usd: usage["cost_usd"].as_f64(),
                        })
                        .await
                        .map_err(|_| RuntimeError::Cancelled)?;
                    }
                    TurnEvent::Done {
                        runtime_session_id: result.runtime_session_id,
                        finish_reason: result.finish_reason.unwrap_or_else(|| "stop".into()),
                    }
                }
                "done" => TurnEvent::Done {
                    runtime_session_id: frame.payload["runtime_session_id"]
                        .as_str()
                        .map(str::to_owned),
                    finish_reason: frame.payload["finish_reason"]
                        .as_str()
                        .unwrap_or("stop")
                        .into(),
                },
                _ => return Ok(None),
            };
            Ok(Some(event))
        }
        .await;
        let event = match parsed {
            Ok(Some(event)) => event,
            Ok(None) => return Ok(()),
            Err(error) => TurnEvent::Error {
                code: "child_protocol_error".into(),
                message: error.to_string(),
                retryable: false,
            },
        };
        // 終了済み stream の送信失敗も接続全体へ伝播させない。
        let _ = tx.send(event).await;

        Ok(())
    }
}
struct TurnGuard {
    hub: Arc<ChildHub>,
    name: String,
    stream: u64,
}
impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.hub
            .turns
            .lock()
            .expect("turns")
            .remove(&(self.name.clone(), self.stream));
        if let Some(child) = self.hub.children.lock().expect("children").get(&self.name) {
            let _ = child.outbox.try_send(Frame {
                stream: self.stream,
                kind: "cancel".into(),
                payload: serde_json::json!({}),
            });
        }
    }
}

struct ControlGuard {
    hub: Arc<ChildHub>,
    name: String,
    stream: u64,
}
impl Drop for ControlGuard {
    fn drop(&mut self) {
        self.hub
            .controls
            .lock()
            .expect("controls")
            .remove(&(self.name.clone(), self.stream));
    }
}
