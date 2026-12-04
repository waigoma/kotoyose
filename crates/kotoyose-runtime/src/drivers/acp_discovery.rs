//! ACP agent の model と thought level の探索。prompt は送らず、`session/new` の応答だけを読む。
use super::{
    acp::{AcpDriver, choices},
    transport::JsonProcess,
};
use crate::RuntimeError;
use kotoyose_domain::Surface;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

/// 探索全体の上限。超えたらプロセスを止めて失敗として返す。
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);

/// agent が報告した選択肢 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentChoice {
    pub id: String,
    pub label: String,
}

/// agent が `session/new` で報告した model と thought level。
/// ACP は thought level を model ごとには報告しない。`base-level` 形式の model ID が並ぶ agent
/// (antigravity) だけは、base ごとの段階をその ID から読み取って `model_thought_levels` に持つ。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AgentCatalog {
    /// 利用者が選ぶ model。`base-level` を base に畳んだ後の一覧。
    pub models: Vec<AgentChoice>,
    /// 全 model 共通の thought level。
    pub thought_levels: Vec<AgentChoice>,
    /// `base-level` 形式から読み取った base ごとの thought level。空なら共通の一覧を使う。
    pub model_thought_levels: std::collections::BTreeMap<String, Vec<AgentChoice>>,
}

impl AgentCatalog {
    /// model が受け付ける thought level。
    /// `base-level` 形式の agent では、段階を持たない base には何も返さない。
    pub fn thought_levels_for(&self, model: &str) -> &[AgentChoice] {
        if self.model_thought_levels.is_empty() {
            &self.thought_levels
        } else {
            self.model_thought_levels
                .get(model)
                .map_or(&[], Vec::as_slice)
        }
    }

    /// `session/new` の結果から model と thought level を取り出す。
    /// model は `models.availableModels` と model の select を合わせて重複を除く。
    /// `name[param=...]` のように model ID が引数を含む agent は、turn が名前で解決できるよう名前を ID にする。
    pub fn from_session(result: &Value) -> Self {
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        choices(&result["models"]["availableModels"], &mut pairs, "modelId");
        let options = result["configOptions"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let selects = || options.iter().filter(|option| option["type"] == "select");
        for option in selects().filter(|o| o["category"] == "model" || o["id"] == "model") {
            choices(&option["options"], &mut pairs, "value");
        }
        let mut thought: Vec<(&str, &str)> = Vec::new();
        for option in selects().filter(|o| o["category"] == "thought_level") {
            choices(&option["options"], &mut thought, "value");
        }
        let pairs = pairs
            .into_iter()
            .map(|(id, name)| match (id.contains('['), name.is_empty()) {
                (true, false) => (name, name),
                _ => (id, name),
            })
            .collect();
        let all = unique(pairs);
        let thought_levels = unique(thought);
        let ids: std::collections::HashSet<&str> = all.iter().map(|c| c.id.as_str()).collect();
        let mut folded = std::collections::HashSet::new();
        let mut model_thought_levels: std::collections::BTreeMap<String, Vec<AgentChoice>> =
            Default::default();
        for choice in &all {
            for level in &thought_levels {
                let base = choice.id.strip_suffix(&format!("-{}", level.id));
                if let Some(base) = base.filter(|base| ids.contains(base)) {
                    folded.insert(choice.id.clone());
                    model_thought_levels
                        .entry(base.to_owned())
                        .or_default()
                        .push(level.clone());
                }
            }
        }
        // 段階の並びは thought level の定義順に揃える。
        for levels in model_thought_levels.values_mut() {
            levels.sort_by_key(|l| thought_levels.iter().position(|t| t.id == l.id));
        }
        Self {
            models: all
                .into_iter()
                .filter(|c| !folded.contains(&c.id))
                .collect(),
            thought_levels,
            model_thought_levels,
        }
    }
}

fn unique(pairs: Vec<(&str, &str)>) -> Vec<AgentChoice> {
    let mut out: Vec<AgentChoice> = Vec::new();
    for (id, name) in pairs {
        if id.is_empty() || out.iter().any(|choice| choice.id == id) {
            continue;
        }
        out.push(AgentChoice {
            id: id.into(),
            label: if name.is_empty() { id } else { name }.into(),
        });
    }
    out
}

impl AcpDriver {
    /// agent を turn と同じ手順で起動し、空の一時ディレクトリで `session/new` までだけ進めて
    /// model と thought level を読む。prompt は送らず、終わったらプロセスを止める。
    /// 失敗の内容にコマンドラインや環境の値は含めない。
    pub async fn discover(&self, isolated: bool) -> Result<AgentCatalog, RuntimeError> {
        self.discover_within(isolated, DISCOVERY_TIMEOUT).await
    }

    /// `discover` の時間上限を指定する版。
    pub async fn discover_within(
        &self,
        isolated: bool,
        limit: Duration,
    ) -> Result<AgentCatalog, RuntimeError> {
        let dir = tempfile::tempdir()?;
        let cwd = dir.path().to_string_lossy().into_owned();
        let cmd = self.build_command(Some(&cwd), isolated, Surface::Read, &[])?;
        let mut process = JsonProcess::spawn(cmd)?;
        let work = self.handshake(&mut process, &cwd);
        let result = tokio::time::timeout(limit, work)
            .await
            .unwrap_or_else(|_| Err(RuntimeError::ProcessFailed("discovery timed out".into())));
        process.close().await;
        result.map(|session| AgentCatalog::from_session(&session))
    }

    async fn handshake(&self, process: &mut JsonProcess, cwd: &str) -> Result<Value, RuntimeError> {
        let init = process
            .request(
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}),
            )
            .await?;
        if init["protocolVersion"] != 1 {
            return Err(RuntimeError::ProtocolError(
                "unsupported ACP version".into(),
            ));
        }
        let method = self.home_auth_methods.iter().find(|method| {
            init["authMethods"].as_array().is_some_and(|methods| {
                methods.iter().any(|v| {
                    v["id"] == method.as_str() && (v["type"].is_null() || v["type"] == "agent")
                })
            })
        });
        let params = json!({"cwd":cwd,"mcpServers":[]});
        match process.request("session/new", params.clone()).await {
            Err(RuntimeError::AuthenticationFailed) => {
                let method = method.ok_or(RuntimeError::AuthenticationFailed)?;
                process
                    .request("authenticate", json!({"methodId":method}))
                    .await?;
                process.request("session/new", params).await
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(id: &str, label: &str) -> AgentChoice {
        AgentChoice {
            id: id.into(),
            label: label.into(),
        }
    }

    #[test]
    fn reads_models_from_both_shapes_and_levels_from_the_thought_select() {
        let catalog = AgentCatalog::from_session(&json!({
            "sessionId": "s",
            "models": {"availableModels": [
                {"modelId": "a", "name": "Alpha"},
                {"modelId": "b"},
            ]},
            "configOptions": [
                {"id": "model", "type": "select", "category": "model", "currentValue": "a",
                 "options": [{"value": "a", "name": "Alpha again"}, {"value": "c", "name": "Gamma"}]},
                {"id": "thought", "type": "select", "category": "thought_level", "currentValue": "low",
                 "options": [
                    {"value": "low", "name": "Low"},
                    {"group": "more", "options": [{"value": "high", "name": "High"}]},
                 ]},
                {"id": "mode", "type": "select", "category": "mode", "options": [{"value": "x", "name": "X"}]},
            ],
        }));
        assert_eq!(
            catalog.models,
            [pair("a", "Alpha"), pair("b", "b"), pair("c", "Gamma")]
        );
        assert_eq!(
            catalog.thought_levels,
            [pair("low", "Low"), pair("high", "High")]
        );
    }

    #[test]
    fn base_level_ids_fold_into_the_base_with_its_own_levels() {
        let catalog = AgentCatalog::from_session(&json!({
            "models": {"availableModels": [
                {"modelId": "g-high", "name": "G (High)"},
                {"modelId": "g-low", "name": "G (Low)"},
                {"modelId": "g", "name": "G"},
                {"modelId": "orchestrator", "name": "Orchestrator"},
            ]},
            "configOptions": [
                {"id": "thought", "type": "select", "category": "thought_level",
                 "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}, {"value": "xhigh", "name": "Extra"}]},
            ],
        }));
        let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["g", "orchestrator"]);
        let levels = |model| -> Vec<&str> {
            catalog
                .thought_levels_for(model)
                .iter()
                .map(|c| c.id.as_str())
                .collect()
        };
        assert_eq!(levels("g"), ["low", "high"]);
        assert!(levels("orchestrator").is_empty());
    }

    #[test]
    fn ids_with_parameters_use_the_name_and_flat_agents_share_the_levels() {
        let catalog = AgentCatalog::from_session(&json!({
            "models": {"availableModels": [
                {"modelId": "grok-4.7[effort=medium,fast=false]", "name": "grok-4.7"},
                {"modelId": "grok-4.7", "name": "Grok 4.7"},
            ]},
            "configOptions": [
                {"id": "thought", "type": "select", "category": "thought_level",
                 "options": [{"value": "low", "name": "Low"}]},
            ],
        }));
        let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["grok-4.7"]);
        assert_eq!(catalog.thought_levels_for("grok-4.7").len(), 1);
    }

    #[test]
    fn a_session_without_either_list_is_empty() {
        assert_eq!(
            AgentCatalog::from_session(&json!({"sessionId": "s"})),
            AgentCatalog::default()
        );
    }
}
