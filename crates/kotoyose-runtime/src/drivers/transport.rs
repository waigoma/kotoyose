use crate::{RuntimeError, isolation::ProcessGuard};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

pub(super) struct JsonProcess {
    pub guard: ProcessGuard,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}
impl JsonProcess {
    pub fn spawn(mut command: tokio::process::Command) -> Result<Self, RuntimeError> {
        let mut child = command.spawn()?;
        let pid = child.id();
        Ok(Self {
            stdin: child.stdin.take().expect("piped stdin"),
            stdout: BufReader::new(child.stdout.take().expect("piped stdout")),
            guard: ProcessGuard(child, pid),
            next_id: 0,
        })
    }
    pub async fn send(&mut self, value: Value) -> Result<(), RuntimeError> {
        let mut bytes = serde_json::to_vec(&value)?;
        if bytes.len() > 1024 * 1024 {
            return Err(RuntimeError::ProtocolError("message too large".into()));
        }
        bytes.push(b'\n');
        self.stdin.write_all(&bytes).await?;
        self.stdin.flush().await?;
        Ok(())
    }
    pub async fn read(&mut self) -> Result<Value, RuntimeError> {
        let mut bytes = Vec::new();
        loop {
            let buf = self.stdout.fill_buf().await?;
            if buf.is_empty() {
                return Err(RuntimeError::ProcessFailed("missing completion".into()));
            }
            let n = buf
                .iter()
                .position(|b| *b == b'\n')
                .map_or(buf.len(), |i| i + 1);
            if bytes.len() + n > 1024 * 1024 {
                return Err(RuntimeError::ProtocolError("message too large".into()));
            }
            let complete = buf[n - 1] == b'\n';
            bytes.extend_from_slice(&buf[..n]);
            self.stdout.consume(n);
            if complete {
                break;
            }
        }
        let value: Value = serde_json::from_slice(&bytes)?;
        if !value.is_object() {
            return Err(RuntimeError::ProtocolError("expected object".into()));
        }
        Ok(value)
    }
    pub async fn read_rpc(&mut self) -> Result<Value, RuntimeError> {
        let value = self.read().await?;
        if value.get("jsonrpc").is_some_and(|v| v != "2.0") {
            return Err(RuntimeError::ProtocolError(
                "invalid JSON-RPC version".into(),
            ));
        }
        Ok(value)
    }
    pub async fn start(&mut self, method: &str, params: Value) -> Result<u64, RuntimeError> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, RuntimeError> {
        let id = self.start(method, params).await?;
        loop {
            let v = self.read_rpc().await?;
            if v["id"] == id {
                return response(&v);
            }
            if v.get("id").is_some() && v.get("method").is_some() {
                self.send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"Method not found"}})).await?;
            }
        }
    }
    pub async fn close(&mut self) {
        crate::isolation::teardown(&mut self.guard.0).await;
    }
}
pub(super) fn response(v: &Value) -> Result<Value, RuntimeError> {
    if v.get("error").is_some() && v.get("result").is_some() {
        return Err(RuntimeError::ProtocolError("ambiguous RPC response".into()));
    }
    if let Some(e) = v.get("error") {
        return Err(match e["code"].as_i64() {
            Some(-32000) => RuntimeError::AuthenticationFailed,
            Some(-32601) => RuntimeError::ProtocolError("method unavailable".into()),
            _ => RuntimeError::ProviderError("RPC rejected".into()),
        });
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| RuntimeError::ProtocolError("missing RPC result".into()))
}
