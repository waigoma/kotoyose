use anyhow::{Result, bail};
use serde_yaml_ng::Value;

// 旧設定を Value として扱っても、型の誤りを既定値として飲み込まない。
pub(crate) fn validate_shapes(source: &Value) -> Result<()> {
    for section in [
        "connections",
        "routes",
        "models",
        "pools",
        "clients",
        "mcps",
        "prompt_files",
        "skill_definitions",
        "settings",
    ] {
        let Some(value) = source.get(section).filter(|v| !v.is_null()) else {
            continue;
        };
        let Some(mapping) = value.as_mapping() else {
            bail!("legacy section must be a mapping (values redacted)");
        };
        if section == "settings" {
            continue;
        }
        for (name, record) in mapping {
            if !name.is_string() || !record.is_mapping() {
                bail!("legacy records must be named mappings (values redacted)");
            }
            validate_record(record)?;
        }
    }
    Ok(())
}
fn validate_record(record: &Value) -> Result<()> {
    for key in [
        "driver",
        "provider",
        "profile",
        "kind",
        "on",
        "route",
        "connection",
        "model",
        "description",
        "config_dir",
        "home",
        "secret",
        "base_url",
        "endpoint",
        "local_llm",
        "data_policy",
        "cwd",
        "reasoning_effort",
        "effort",
        "fixed_conversation_key",
        "approval",
        "max_surface",
        "path",
        "plugin",
        "skill",
        "place",
        "surface",
    ] {
        if record
            .get(key)
            .is_some_and(|v| !v.is_null() && !v.is_string())
        {
            bail!("legacy string field has invalid type (values redacted)");
        }
    }
    for key in [
        "show_quota",
        "allow_cwd_override",
        "bare",
        "allow_full",
        "full",
    ] {
        if record
            .get(key)
            .is_some_and(|v| !v.is_null() && !v.is_bool())
        {
            bail!("legacy boolean field has invalid type (values redacted)");
        }
    }
    if record
        .get("timeout_seconds")
        .is_some_and(|v| !v.is_null() && v.as_u64().is_none())
    {
        bail!("timeout_seconds must be a positive integer");
    }
    for key in ["agent", "allow"] {
        if let Some(nested) = record.get(key).filter(|v| !v.is_null()) {
            if !nested.is_mapping() {
                bail!("legacy policy field must be a mapping");
            }
            validate_record(nested)?;
        }
    }
    Ok(())
}
