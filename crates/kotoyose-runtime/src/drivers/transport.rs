use crate::{RuntimeError, isolation::ProcessGuard};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

pub(super) struct JsonProcess {
    pub guard: ProcessGuard,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    stderr: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    stderr_task: tokio::task::JoinHandle<()>,
    secrets: Vec<String>,
}
impl JsonProcess {
    pub fn spawn(mut command: tokio::process::Command) -> Result<Self, RuntimeError> {
        let secrets: Vec<String> = command
            .as_std()
            .get_envs()
            .filter_map(|(key, value)| {
                let key = key.to_string_lossy().to_ascii_uppercase();
                (key.contains("TOKEN") || key.contains("SECRET") || key.contains("API_KEY"))
                    .then(|| value.map(|v| v.to_string_lossy().into_owned()))
                    .flatten()
            })
            .collect();
        let mut child = command.spawn()?;
        let pid = child.id();
        let stderr = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let tail = stderr.clone();
        let mut pipe = child.stderr.take().expect("piped stderr");
        let stderr_task = tokio::spawn(async move {
            let mut buffer = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut buffer).await {
                if n == 0 {
                    break;
                }
                let mut tail = tail.lock().expect("stderr tail");
                tail.extend_from_slice(&buffer[..n]);
                let excess = tail.len().saturating_sub(4096);
                tail.drain(..excess);
            }
        });
        Ok(Self {
            stderr,
            stderr_task,
            secrets,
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
                // stdout が閉じても stderr の EOF は遅れることがある。待機は有界にする。
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(200),
                    &mut self.stderr_task,
                )
                .await;
                let tail = self.stderr.lock().expect("stderr tail");
                let context = crate::redact::redact(&String::from_utf8_lossy(&tail), &self.secrets);
                tracing::warn!(stderr = %context, "process exited unexpectedly");
                let classified = RuntimeError::classify_provider(&json!({"message":context}));
                if matches!(classified, RuntimeError::RateLimited { .. }) {
                    return Err(classified);
                }
                return Err(RuntimeError::ProcessFailed(
                    "process exited unexpectedly".into(),
                ));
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
        self.stderr_task.abort();
    }
}
pub(super) fn response(v: &Value) -> Result<Value, RuntimeError> {
    if v.get("error").is_some() && v.get("result").is_some() {
        return Err(RuntimeError::ProtocolError("ambiguous RPC response".into()));
    }
    if let Some(e) = v.get("error") {
        let classified = RuntimeError::classify_provider(e);
        if matches!(
            classified,
            RuntimeError::RateLimited { .. } | RuntimeError::AuthenticationFailed
        ) {
            return Err(classified);
        }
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

impl Drop for JsonProcess {
    fn drop(&mut self) {
        self.stderr_task.abort();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn drains_stderr_beyond_pipe_capacity_and_redacts_tail() {
        let mut command = crate::isolation::command(
            "sh",
            &[
                "-c".into(),
                "head -c 100000 /dev/zero >&2; printf 'END secret-value sk-ant-token' >&2".into(),
            ],
            None,
        );
        command.env("TEST_API_KEY", "secret-value");
        let mut process = JsonProcess::spawn(command).unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_secs(5), process.read())
            .await
            .unwrap()
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("process exited unexpectedly"));
        assert!(!message.contains("secret-value"));
        assert!(process.stderr.lock().unwrap().len() <= 4096);
        process.close().await;
    }
    #[test]
    fn rpc_limit_is_retryable() {
        assert!(matches!(
            response(&json!({"error":{"code":429,"message":"RESOURCE_EXHAUSTED"}})),
            Err(RuntimeError::RateLimited { .. })
        ));
    }
}
