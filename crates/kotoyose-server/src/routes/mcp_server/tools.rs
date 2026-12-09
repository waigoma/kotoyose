//! `/v1/mcp` が公開する 5 つのツール。スキーマと説明は表で持ち、入力は型付きで読む。
use crate::{
    delegation::{AgentCall, Caller, ToolError, Workspace},
    state::AppState,
};
use kotoyose_domain::delegation::{ComposeRequest, Target};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    ListAgents,
    AskAgent,
    StartAgent,
    AgentStatus,
    CancelAgent,
}

impl Tool {
    /// `tools/list` に並べる順。
    const ALL: [Self; 5] = [
        Self::ListAgents,
        Self::AskAgent,
        Self::StartAgent,
        Self::AgentStatus,
        Self::CancelAgent,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::ListAgents => "list_agents",
            Self::AskAgent => "ask_agent",
            Self::StartAgent => "start_agent",
            Self::AgentStatus => "agent_status",
            Self::CancelAgent => "cancel_agent",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::ListAgents => {
                "List the agents you can delegate to by name, and the team frame you can compose within. compose.place defaults to your own place."
            }
            Self::AskAgent => {
                "Give a task to an agent and wait for its answer. Name an agent with alias, or compose one with compose."
            }
            Self::StartAgent => {
                "Give a task to an agent without waiting. The agent belongs to this conversation and keeps running after your turn ends; in a Console conversation you are woken with its result when it finishes; otherwise read it with agent_status. The run limit is the toolset's background.timeout_minutes (60 if unset). Returns a task_id; agent_status reads the state."
            }
            Self::AgentStatus => "Read the state and result of an agent started with start_agent.",
            Self::CancelAgent => "Cancel a running agent and return its final state.",
        }
    }

    fn schema(self) -> Value {
        match self {
            Self::ListAgents => json!({"type": "object", "properties": {}}),
            Self::AskAgent | Self::StartAgent => agent_schema(),
            Self::AgentStatus => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string", "description": "The task_id returned by start_agent."},
                    "wait_seconds": {"type": "integer", "description": "Wait up to this many seconds (max 300) for the agent to finish before answering."},
                },
                "required": ["task_id"],
            }),
            Self::CancelAgent => json!({
                "type": "object",
                "properties": {"task_id": {"type": "string", "description": "The task_id returned by start_agent."}},
                "required": ["task_id"],
            }),
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }
}

/// `ask_agent` と `start_agent` の入力スキーマ。
fn agent_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "alias": {"type": "string", "description": "A named agent from list_agents. Give either alias or compose."},
            "compose": {
                "type": "object",
                "description": "A one-off combination inside your team frame. Give either alias or compose. The place defaults to your own place.",
                "properties": {
                    "model": {"type": "string", "description": "A model as provider/model (see list_agents team.models), or a combo name."},
                    "effort": {"type": "string", "description": "Reasoning effort the model offers. Not for combos."},
                    "toolset": {"type": "string"},
                    "place": {"type": "string"},
                    "approval": {"type": "string", "description": "An approval preset id, at or below your team limit."},
                },
                "required": ["model"],
            },
            "task": {"type": "string", "description": "What the agent should do."},
            "conversation_id": {"type": "string", "description": "Continue an earlier conversation returned by a previous call."},
            "worktree": {"type": "boolean", "description": "Run the agent in a new git worktree of cwd's repository (branch kotoyose/<task>), kept afterwards for you to review and merge. Uncommitted changes in cwd are not included."},
            "cwd": {"type": "string", "description": "A working folder inside the place's roots."},
            "effort": {"type": "string", "description": "Reasoning effort, when the agent offers choices (see efforts in list_agents)."},
        },
        "required": ["task"],
    })
}

/// `tools/list` の本体。
pub(super) fn definitions() -> Vec<Value> {
    Tool::ALL
        .into_iter()
        .map(|tool| {
            json!({
                "name": tool.name(),
                "description": tool.description(),
                "inputSchema": tool.schema(),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct AgentArgs {
    alias: Option<String>,
    compose: Option<ComposeRequest>,
    #[serde(default)]
    task: String,
    conversation_id: Option<String>,
    cwd: Option<String>,
    effort: Option<String>,
    worktree: Option<bool>,
}

#[derive(Deserialize)]
struct TaskArgs {
    task_id: String,
}

#[derive(Deserialize)]
struct StatusArgs {
    task_id: String,
    wait_seconds: Option<u64>,
}

impl AgentArgs {
    fn into_call(self) -> Result<AgentCall, ToolError> {
        let target = match (self.alias, self.compose) {
            (Some(alias), None) => Target::Named(alias),
            (None, Some(compose)) => Target::Compose(compose),
            _ => return Err(ToolError("Give either alias or compose".into())),
        };
        Ok(AgentCall {
            target,
            task: self.task,
            conversation_id: self.conversation_id,
            cwd: self.cwd,
            effort: self.effort,
            workspace: match self.worktree {
                Some(true) => Workspace::Worktree,
                Some(false) | None => Workspace::Shared,
            },
        })
    }
}

fn arguments<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ToolError> {
    // 2.2 で compose の engine は model (provider/model か combo 名) に替わった。
    if let Some(compose) = value.get("compose").and_then(Value::as_object)
        && compose.contains_key("engine")
        && !compose.contains_key("model")
    {
        return Err(ToolError(
            "compose.engine was replaced by compose.model: give a model as provider/model (see team.models in list_agents) or a combo name".into(),
        ));
    }
    serde_json::from_value(value).map_err(|error| ToolError(format!("Invalid arguments: {error}")))
}

/// 解釈済みの `tools/call`。
pub(super) struct ToolCall {
    tool: Tool,
    arguments: Value,
}

impl ToolCall {
    /// 未知のツール名は JSON-RPC の引数エラー。引数の中身の誤りはツールの失敗として実行時に返す。
    pub(super) fn parse(params: &Value) -> Result<Self, String> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or("params.name is required")?;
        let tool = Tool::from_name(name).ok_or_else(|| format!("Unknown tool: {name}"))?;
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(value) => value.clone(),
        };
        Ok(Self { tool, arguments })
    }

    pub(super) async fn run(
        self,
        state: &Arc<AppState>,
        caller: &Caller,
    ) -> Result<Value, ToolError> {
        let service = &state.delegation;
        match self.tool {
            Tool::ListAgents => service.list(state, caller).await,
            Tool::AskAgent => {
                let call = arguments::<AgentArgs>(self.arguments)?.into_call()?;
                service.ask(state, caller, call).await
            }
            Tool::StartAgent => {
                let call = arguments::<AgentArgs>(self.arguments)?.into_call()?;
                service.start(state, caller, call).await
            }
            Tool::AgentStatus => {
                let args = arguments::<StatusArgs>(self.arguments)?;
                service
                    .status(
                        caller,
                        &args.task_id,
                        args.wait_seconds.map(Duration::from_secs),
                    )
                    .await
            }
            Tool::CancelAgent => {
                service
                    .cancel(caller, &arguments::<TaskArgs>(self.arguments)?.task_id)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_listed_once_with_a_schema_and_resolves_by_name() {
        let definitions = definitions();
        assert_eq!(definitions.len(), Tool::ALL.len());
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.name()), Some(tool));
        }
        assert_eq!(Tool::from_name("nope"), None);
    }

    #[test]
    fn alias_xor_compose() {
        let args = |value: Value| arguments::<AgentArgs>(value).unwrap().into_call();
        assert!(args(json!({"alias": "a", "task": "t"})).is_ok());
        assert!(args(json!({"compose": {"model": "p/e", "place": "p"}, "task": "t"})).is_ok());
        let both = json!({"alias": "a", "compose": {"model": "p/e", "place": "p"}, "task": "t"});
        assert_eq!(
            args(both).err().unwrap().to_string(),
            "Give either alias or compose"
        );
        assert!(args(json!({"task": "t"})).is_err());
        assert!(arguments::<AgentArgs>(json!({"compose": {"model": "p/e"}})).is_ok());
        let old =
            arguments::<AgentArgs>(json!({"compose": {"engine": "e", "place": "p"}, "task": "t"}));
        assert!(
            old.err()
                .unwrap()
                .to_string()
                .contains("compose.engine was replaced by compose.model")
        );
    }

    #[test]
    fn parse_rejects_unknown_tools_and_defaults_arguments() {
        assert!(ToolCall::parse(&json!({"name": "nope"})).is_err());
        assert!(ToolCall::parse(&json!({})).is_err());
        let call = ToolCall::parse(&json!({"name": "list_agents"})).unwrap();
        assert_eq!(call.arguments, json!({}));
    }
}

#[cfg(test)]
mod approval_free {
    use super::Tool;

    /// 承認を省く道具の一覧 (domain) と、公開する道具の名前が一致する。
    #[test]
    fn published_tools_match_the_approval_free_list() {
        let names: Vec<&str> = Tool::ALL.iter().map(|tool| tool.name()).collect();
        assert_eq!(names, kotoyose_domain::delegation::DELEGATION_TOOLS);
    }
}
