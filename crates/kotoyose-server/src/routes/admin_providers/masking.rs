use serde_json::{Value, json};

pub(crate) fn mask_inline_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = key.to_ascii_lowercase();
                if (key == "authorization"
                    || key == "proxy-authorization"
                    || key.contains("key")
                    || key.contains("token")
                    || key.contains("secret")
                    || key.contains("password"))
                    && let Some(text) = value.as_str()
                    && !text.is_empty()
                    && crate::mcp::secret_reference("headers", text).is_none()
                {
                    *value = json!("***");
                } else {
                    mask_inline_secrets(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_inline_secrets),
        _ => {}
    }
}

pub(super) fn mask_setting_values(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = key.to_ascii_lowercase();
                if ["token", "secret", "password", "api_key", "authorization"]
                    .iter()
                    .any(|part| key.contains(part))
                    && !value.is_object()
                    && !value.is_array()
                {
                    *value = match value.as_str().filter(|s| !s.is_empty()) {
                        Some(s) if s.starts_with("secret:") => {
                            json!({"set":true,"hint":s,"secret":s.strip_prefix("secret:").unwrap()})
                        }
                        Some(s) => {
                            json!({"set":true,"hint":format!("…{}",s.chars().skip(s.chars().count().saturating_sub(4)).collect::<String>())})
                        }
                        None => json!({"set":false}),
                    };
                } else {
                    mask_setting_values(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_setting_values),
        _ => {}
    }
}
