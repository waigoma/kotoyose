use kotoyose_protocol::{LoginState, StatusOperation};
use serde_json::{Value, json};

pub(super) const ANTIGRAVITY_ARGV: &[&str] = &["-p", "/usage", "--output-format", "json"];
const CODEX_STATUS: &[&str] = &["login", "status"];
const SIGNED_OUT: &str = "(?i)not logged in|not authenticated";
const AGY_SIGNED_OUT: &str = "(?i)not logged in|not authenticated|authentication failed";

/// 組み込み CLI のログイン状態を調べるための固定設定。
pub struct StatusCheck {
    /// 実行ファイル名を除いた固定引数。
    pub argv: &'static [&'static str],
    success_json: Option<(&'static str, JsonValue)>,
    signed_out_pattern: &'static str,
    verification_pattern: Option<&'static str>,
    /// Child の照会に用いる秒数。
    pub timeout_seconds: u32,
}

#[derive(Clone, Copy)]
enum JsonValue {
    True,
    Text(&'static str),
}

const fn check(
    argv: &'static [&'static str],
    success_json: Option<(&'static str, JsonValue)>,
) -> StatusCheck {
    StatusCheck {
        argv,
        success_json,
        signed_out_pattern: SIGNED_OUT,
        verification_pattern: None,
        timeout_seconds: 15,
    }
}

const CHECKS: &[(&str, StatusCheck)] = &[
    (
        "claude",
        check(
            &["auth", "status", "--json"],
            Some(("loggedIn", JsonValue::True)),
        ),
    ),
    ("codex", check(CODEX_STATUS, None)),
    (
        "cursor",
        check(
            &["status", "--format", "json"],
            Some(("isAuthenticated", JsonValue::True)),
        ),
    ),
    (
        "grok",
        StatusCheck {
            verification_pattern: Some("(?i)not authenticated"),
            ..check(&["models"], None)
        },
    ),
    (
        "antigravity",
        StatusCheck {
            signed_out_pattern: AGY_SIGNED_OUT,
            verification_pattern: Some(AGY_SIGNED_OUT),
            ..check(
                ANTIGRAVITY_ARGV,
                Some(("status", JsonValue::Text("SUCCESS"))),
            )
        },
    ),
];

/// 正規化済みのプロバイダー名で検索し、未対応なら None を返す。
pub fn status_check(provider: &str) -> Option<&'static StatusCheck> {
    CHECKS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, check)| check)
}

/// Child が組み込み CLI の状態照会に使う操作を組み立てる。
pub fn builtin_status(provider: &str) -> Option<StatusOperation> {
    let check = status_check(provider)?;
    Some(check.operation(Some(check.signed_out_pattern)))
}

/// Host の対話ログイン後検証用。既存 CLI ごとの出力判定を維持する。
pub fn verification_status(provider: &str) -> Option<StatusOperation> {
    let check = status_check(provider)?;
    Some(check.operation(check.verification_pattern))
}

/// 終了コードだけでは認証状態を識別できない操作をローカル確認から外す。
pub fn supports_login_status(spec: &StatusOperation) -> bool {
    spec.success_json_field.is_some() || spec.argv == CODEX_STATUS
}

impl StatusCheck {
    fn operation(&self, signed_out_pattern: Option<&str>) -> StatusOperation {
        StatusOperation {
            argv: self.argv.iter().map(|arg| (*arg).into()).collect(),
            timeout_seconds: self.timeout_seconds,
            signed_out_pattern: signed_out_pattern.map(str::to_owned),
            success_json_field: self.success_json.map(|(field, _)| field.into()),
            success_json_value: self.success_json.map(|(_, value)| match value {
                JsonValue::True => json!(true),
                JsonValue::Text(text) => json!(text),
            }),
        }
    }
}

/// ローカル表示では、判定根拠に乏しい JSON を不明として扱えるようにする。
#[derive(Clone, Copy)]
pub enum StatusMode {
    Runner,
    LoginCheck,
}

/// 終了済みの CLI 出力からログイン状態を判定できない理由。
#[derive(Debug, thiserror::Error)]
pub enum StatusError {
    #[error("invalid signed-out pattern")]
    InvalidPattern(#[from] regex::Error),
    #[error("invalid status JSON")]
    InvalidJson(#[from] serde_json::Error),
    #[error("status JSON does not establish login state")]
    Inconclusive,
}

/// 終了済みの状態照会を分類する。タイムアウトと起動失敗は呼び出し側で扱う。
pub fn classify_status(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
    spec: &StatusOperation,
    mode: StatusMode,
) -> Result<LoginState, StatusError> {
    if let Some(pattern) = &spec.signed_out_pattern {
        let pattern = regex::Regex::new(pattern)?;
        if pattern.is_match(&String::from_utf8_lossy(stdout))
            || pattern.is_match(&String::from_utf8_lossy(stderr))
        {
            return Ok(LoginState::LoggedOut);
        }
    }
    if let Some(field) = &spec.success_json_field {
        let value: Value = serde_json::from_slice(stdout)?;
        let actual = value.get(field);
        let expected = spec.success_json_value.as_ref();
        if success && actual.is_some() && actual == expected {
            return Ok(LoginState::LoggedIn);
        }
        if matches!(mode, StatusMode::LoginCheck)
            && !(expected == Some(&Value::Bool(true)) && actual == Some(&Value::Bool(false)))
        {
            return Err(StatusError::Inconclusive);
        }
        return Ok(LoginState::LoggedOut);
    }
    Ok(if success {
        LoginState::LoggedIn
    } else {
        LoginState::LoggedOut
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_status_contract() {
        let status = builtin_status("antigravity").unwrap();
        assert_eq!(status.argv, ["-p", "/usage", "--output-format", "json"]);
        assert_eq!(status.success_json_field.as_deref(), Some("status"));
        assert_eq!(status.success_json_value, Some(json!("SUCCESS")));

        for (success, stdout, expected) in [
            (
                true,
                br#"{"status":"SUCCESS"}"#.as_slice(),
                LoginState::LoggedIn,
            ),
            (
                false,
                br#"{"status":"SUCCESS"}"#.as_slice(),
                LoginState::LoggedOut,
            ),
            (
                true,
                br#"{"status":"ERROR","error":"authentication failed or timed out"}"#.as_slice(),
                LoginState::LoggedOut,
            ),
            (
                true,
                br#"{"status":"ERROR"}"#.as_slice(),
                LoginState::LoggedOut,
            ),
        ] {
            assert_eq!(
                classify_status(success, stdout, b"", &status, StatusMode::Runner).unwrap(),
                expected
            );
        }
    }
}
