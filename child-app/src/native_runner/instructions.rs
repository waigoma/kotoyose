use anyhow::{Context, Result, ensure};
use serde_json::Value;

pub(super) fn system_prompt(payload: &Value) -> Result<Option<String>> {
    let mut texts = if let Some(system) = payload["system_prompt"].as_str() {
        vec![system.to_owned()]
    } else {
        payload["prompts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    for skill in payload["skills"].as_array().into_iter().flatten() {
        let name = skill["name"].as_str().context("invalid skill name")?;
        let text = skill["text"].as_str().context("invalid skill text")?;
        ensure!(!name.is_empty(), "empty skill name");
        texts.push(format!("# Skill: {name}\n\n{text}"));
    }
    let text = texts.join("\n\n");
    Ok((!text.is_empty()).then_some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn combines_prompts_and_selected_skills() {
        assert_eq!(
            system_prompt(
                &json!({"prompts":["system"],"skills":[{"name":"review","text":"instructions"}]})
            )
            .unwrap()
            .as_deref(),
            Some("system\n\n# Skill: review\n\ninstructions")
        );
        assert_eq!(system_prompt(&json!({})).unwrap(), None);
        assert!(system_prompt(&json!({"skills":[{"name":"review"}]})).is_err());
    }
}
