//! MCP 下書きの生成。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use kotoyose_domain::{McpServer, config::valid_slug};
use regex::Regex;
use serde_json::Value;

use crate::{
    bundle::{Ignored, PluginPart},
    model::{DraftWarning, McpDraft},
    tree::FileTree,
};

const MCP_FILE: &str = ".mcp.json";
const MANIFEST_FILE: &str = ".claude-plugin/plugin.json";
const RUNTIMES: &[&str] = &[
    "npx", "uvx", "node", "python", "python3", "bunx", "deno", "docker",
];
const PLUGIN_ROOT: &str = "CLAUDE_PLUGIN_ROOT";

static VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{([^{}]+)\}").expect("valid variable regex"));
static SECRET_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("valid variable name regex"));
static HEADER_SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z][A-Za-z0-9-]{0,31} $").expect("valid header scheme regex")
});

#[derive(Clone, Copy)]
enum TextKind {
    Plain,
    Header,
}

fn convert(text: &mut String, kind: TextKind, warnings: &mut Vec<DraftWarning>) {
    for capture in VARIABLE.captures_iter(text) {
        let token = capture.get(0).expect("complete variable match");
        let name = &capture[1];
        let prefix = &text[..token.start()];
        let warning = if name == PLUGIN_ROOT {
            DraftWarning::PluginRoot
        } else if token.end() == text.len()
            && SECRET_NAME.is_match(name)
            && (prefix.is_empty()
                || matches!(kind, TextKind::Header) && HEADER_SCHEME.is_match(prefix))
        {
            let warning = DraftWarning::Secret { name: name.into() };
            *text = format!("{prefix}secret:{name}");
            push_warning(warnings, warning);
            return;
        } else {
            DraftWarning::Variable { name: name.into() }
        };
        push_warning(warnings, warning);
    }
}

fn push_warning(warnings: &mut Vec<DraftWarning>, warning: DraftWarning) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

enum Source<'a> {
    Inline(&'a Value),
    File(&'a str),
}

fn file_config(tree: &FileTree, path: &str) -> Option<Value> {
    serde_json::from_slice(tree.get(path)?).ok()
}

fn server_config(value: &Value) -> Result<McpServer, String> {
    let Some(fields) = value.as_object() else {
        return Err("invalid server configuration".into());
    };
    let transport = match (fields.get("type"), fields.get("command"), fields.get("url")) {
        (Some(Value::String(kind)), _, _) => kind.as_str(),
        (Some(_), _, _) => return Err("invalid server type".into()),
        (None, Some(_), _) => "stdio",
        (None, None, Some(_)) => "http",
        (None, None, None) => return Err("missing command or url".into()),
    };
    let keys: &[&str] = match transport {
        "stdio" => &["command", "args", "env"],
        "http" | "sse" => &["url", "headers"],
        other => return Err(format!("type {other} is not supported")),
    };
    let mut config = serde_json::Map::from_iter(
        keys.iter()
            .filter_map(|&key| fields.get(key).map(|value| (key.into(), value.clone()))),
    );
    config.insert("type".into(), transport.into());
    serde_json::from_value(Value::Object(config)).map_err(|_| "invalid server configuration".into())
}

fn convert_server(server: &mut McpServer) -> Vec<DraftWarning> {
    let mut warnings = Vec::new();
    match server {
        McpServer::Stdio { command, args, env } => {
            if RUNTIMES.contains(&command.as_str()) {
                warnings.push(DraftWarning::NeedsRuntime {
                    command: command.clone(),
                });
            }
            convert(command, TextKind::Plain, &mut warnings);
            for value in args.iter_mut().chain(env.values_mut()) {
                convert(value, TextKind::Plain, &mut warnings);
            }
        }
        McpServer::Http { url, headers } | McpServer::Sse { url, headers } => {
            convert(url, TextKind::Plain, &mut warnings);
            for value in headers.values_mut() {
                convert(value, TextKind::Header, &mut warnings);
            }
        }
    }
    warnings
}

fn unique_name(
    name: &str,
    used: &mut BTreeSet<String>,
    next_suffix: &mut BTreeMap<String, usize>,
) -> String {
    let mut base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    if !valid_slug(&base) {
        base = base.replace("..", "--");
        if !valid_slug(&base) {
            base = "mcp".into();
        }
    }
    if used.insert(base.clone()) {
        return base;
    }
    let suffix = next_suffix.entry(base.clone()).or_insert(2);
    loop {
        let candidate = format!("{base}-{suffix}");
        *suffix += 1;
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
}

/// プラグインの MCP 設定を選別済みツリーから読み取り、下書きと取り込み対象外のサーバーを返す。
/// 設定ファイルの参照はツリー内の相対パスに限り、コマンドの実行や変数の解決は行わない。
pub fn plugin_mcp_drafts(
    tree: &FileTree,
    manifest: Option<&Value>,
) -> (Vec<McpDraft>, Vec<Ignored>) {
    let sources: Vec<_> = match manifest.and_then(|value| value.get("mcpServers")) {
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(value))
            .iter()
            .map(|value| match value.as_str() {
                Some(path) => Source::File(path.trim_start_matches("./")),
                None => Source::Inline(value),
            })
            .collect(),
        None => vec![Source::File(MCP_FILE)],
    };
    let mut used = BTreeSet::new();
    let mut next_suffix = BTreeMap::new();
    let mut drafts = Vec::new();
    let mut ignored = Vec::new();

    for source in sources {
        let file;
        let (path, config) = match source {
            Source::Inline(value) => (MANIFEST_FILE, value),
            Source::File(path) => {
                let Some(value) = file_config(tree, path) else {
                    // 読めない設定からは下書きを作らない。ほかの設定の読み取りは続ける。
                    continue;
                };
                file = value;
                (path, file.get("mcpServers").unwrap_or(&file))
            }
        };
        let Some(servers) = config.as_object() else {
            continue;
        };
        for (name, value) in servers {
            match server_config(value) {
                Ok(mut server) => {
                    let warnings = convert_server(&mut server);
                    drafts.push(McpDraft {
                        name: unique_name(name, &mut used, &mut next_suffix),
                        server,
                        warnings,
                    });
                }
                Err(reason) => ignored.push(Ignored {
                    path: path.into(),
                    part: PluginPart::McpServer {
                        name: name.clone(),
                        reason,
                    },
                }),
            }
        }
    }

    (drafts, ignored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree(config: &Value) -> FileTree {
        let mut tree = FileTree::default();
        tree.insert(".mcp.json".into(), config.to_string().into_bytes());
        tree
    }

    #[test]
    fn plugin_layout_collects_skills_drafts_and_ignored_parts() {
        use crate::bundle::{LayoutHint, interpret};
        use crate::policy::Limits;

        let mut tree = tree(&json!({"fallback": {"command": "run"}}));
        tree.insert(
            MANIFEST_FILE.into(),
            br#"{"mcpServers":{"chosen":{"command":"run"},"ignored":{"type":"ws"}}}"#.to_vec(),
        );
        tree.insert("skills/demo/SKILL.md".into(), b"# Demo".to_vec());
        tree.insert("commands/demo.md".into(), b"# Demo".to_vec());

        let bundle = interpret(tree, Vec::new(), LayoutHint::Auto, "demo", &Limits::DEFAULT)
            .expect("valid plugin");
        assert_eq!(bundle.skills[0].name, "demo");
        assert_eq!(bundle.mcp_drafts.len(), 1);
        assert_eq!(bundle.mcp_drafts[0].name, "chosen");
        assert_eq!(bundle.ignored.len(), 2);
        assert_eq!(bundle.ignored[0].part, PluginPart::Commands);
        assert_eq!(bundle.ignored[1].path, MANIFEST_FILE);
    }

    #[test]
    fn mcp_json_bare_map_and_wrapped_forms() {
        let map = json!({"mcp": {"url": "https://example.test/mcp"}});
        for config in [map.clone(), json!({"mcpServers": map})] {
            let (drafts, ignored) = plugin_mcp_drafts(&tree(&config), None);
            assert!(ignored.is_empty());
            assert_eq!(drafts.len(), 1);
            assert!(matches!(drafts[0].server, McpServer::Http { .. }));
        }
    }

    #[test]
    fn env_variable_becomes_secret_reference() {
        let (drafts, _) = plugin_mcp_drafts(
            &tree(&json!({
                "local": {"command": "runner", "env": {"API_KEY": "${API_KEY}"}},
                "remote": {"type": "sse", "url": "https://example.test/mcp",
                           "headers": {"Authorization": "Bearer ${TOKEN}"}}
            })),
            None,
        );
        assert!(matches!(&drafts[0].server, McpServer::Stdio {env, ..}
            if env["API_KEY"] == "secret:API_KEY"));
        assert_eq!(
            drafts[0].warnings,
            [DraftWarning::Secret {
                name: "API_KEY".into()
            }]
        );
        assert!(matches!(&drafts[1].server, McpServer::Sse {headers, ..}
            if headers["Authorization"] == "Bearer secret:TOKEN"));
    }

    #[test]
    fn plugin_root_kept_with_warning() {
        let (drafts, _) = plugin_mcp_drafts(
            &tree(&json!({
                "local": {"type": "stdio", "command": "${CLAUDE_PLUGIN_ROOT}/run",
                          "args": ["--dir=${DIR}"]}
            })),
            None,
        );
        assert!(
            matches!(&drafts[0].server, McpServer::Stdio {command, args, ..}
            if command == "${CLAUDE_PLUGIN_ROOT}/run" && args == &["--dir=${DIR}"])
        );
        assert_eq!(
            drafts[0].warnings,
            [
                DraftWarning::PluginRoot,
                DraftWarning::Variable { name: "DIR".into() }
            ]
        );
    }

    #[test]
    fn npx_command_warns_needs_runtime() {
        let (drafts, _) = plugin_mcp_drafts(&tree(&json!({"mcp": {"command":"npx"}})), None);
        assert_eq!(
            drafts[0].warnings,
            [DraftWarning::NeedsRuntime {
                command: "npx".into()
            }]
        );
    }

    #[test]
    fn manifest_sources_use_ordered_unique_slugs_and_report_unsupported_types() {
        let tree = tree(&json!({
            "same name": {"command":"run"},
            "unsupported": {"type":"ws"}
        }));
        let manifest = json!({"mcpServers": [
            {"same-name": {"command":"run"}},
            "./.mcp.json",
            {"same-name-2": {"url":"https://example.test"}}
        ]});
        let (drafts, ignored) = plugin_mcp_drafts(&tree, Some(&manifest));
        assert_eq!(
            drafts
                .iter()
                .map(|draft| draft.name.as_str())
                .collect::<Vec<_>>(),
            ["same-name", "same-name-2", "same-name-2-2"]
        );
        assert_eq!(ignored[0].path, ".mcp.json");
        assert_eq!(
            ignored[0].part,
            PluginPart::McpServer {
                name: "unsupported".into(),
                reason: "type ws is not supported".into()
            }
        );
    }
}
