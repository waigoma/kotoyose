//! MCP 下書きの生成。

use std::collections::BTreeMap;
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
const DIRECT_SECRET: &str = "refers to a Secret directly; plugins may only use ${VAR} placeholders";
const PLUGIN_ROOT: &str = "CLAUDE_PLUGIN_ROOT";

static VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{([^}]*)\}").expect("valid variable regex"));
static SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").expect("valid variable name regex")
});
static HEADER_SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z][A-Za-z0-9-]{0,31} $").expect("valid header scheme regex")
});

#[derive(Clone, Copy)]
enum TextKind {
    Plain,
    Env,
    Header,
}

fn convert(text: &mut String, kind: TextKind, warnings: &mut Vec<DraftWarning>) {
    for capture in VARIABLE.captures_iter(text) {
        let token = capture.get(0).expect("complete variable match");
        let name = &capture[1];
        let prefix = &text[..token.start()];
        let warning = if name == PLUGIN_ROOT {
            DraftWarning::PluginRoot
        } else if !SECRET_NAME.is_match(name) {
            DraftWarning::InvalidVariable
        } else if token.end() == text.len()
            && (!matches!(kind, TextKind::Plain) && prefix.is_empty()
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

fn server_config(value: &Value) -> Result<(McpServer, Vec<DraftWarning>), String> {
    let Some(fields) = value.as_object() else {
        return Err("invalid server configuration".into());
    };
    if ["env", "headers"]
        .iter()
        .filter_map(|key| fields.get(*key)?.as_object())
        .flat_map(serde_json::Map::values)
        .filter_map(Value::as_str)
        .any(|text| {
            text.split_once("secret:")
                .is_some_and(|(prefix, _)| prefix.is_empty() || HEADER_SCHEME.is_match(prefix))
        })
    {
        return Err(DIRECT_SECRET.into());
    }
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
    let mut server = serde_json::from_value(Value::Object(config))
        .map_err(|_| "invalid server configuration".to_owned())?;
    let mut warnings = Vec::new();
    convert_server(&mut server, &mut warnings);
    if fields
        .keys()
        .any(|key| key != "type" && !keys.contains(&key.as_str()))
    {
        warnings.push(DraftWarning::OmittedFields);
    }
    Ok((server, warnings))
}

fn convert_server(server: &mut McpServer, warnings: &mut Vec<DraftWarning>) {
    match server {
        McpServer::Stdio { command, args, env } => {
            let basename = command.rsplit(['/', '\\']).next().unwrap_or(command);
            let runtime = basename.strip_suffix(".cmd").unwrap_or(basename);
            if RUNTIMES.contains(&runtime) {
                warnings.push(DraftWarning::NeedsRuntime {
                    command: command.clone(),
                });
            }
            convert(command, TextKind::Plain, warnings);
            for value in args {
                convert(value, TextKind::Plain, warnings);
            }
            for value in env.values_mut() {
                convert(value, TextKind::Env, warnings);
            }
        }
        McpServer::Http { url, headers } | McpServer::Sse { url, headers } => {
            convert(url, TextKind::Plain, warnings);
            for value in headers.values_mut() {
                convert(value, TextKind::Header, warnings);
            }
        }
    }
}

fn unique_name(
    name: &str,
    used: &mut BTreeMap<String, String>,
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
    if let Some(original) = used.get(&base) {
        // 採番で生成済みの名前に衝突した場合は元の名前の連番を続ける。
        base = original.clone();
    } else {
        used.insert(base.clone(), base.clone());
        return base;
    }
    let suffix = next_suffix.entry(base.clone()).or_insert(2);
    loop {
        let candidate = format!("{base}-{suffix}");
        *suffix += 1;
        if !used.contains_key(&candidate) {
            used.insert(candidate.clone(), base.clone());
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
    let mut used = BTreeMap::new();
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
                Ok((server, warnings)) => {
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
        for command in ["npx", "/usr/bin/node", r"C:\bin\npx.cmd"] {
            let (drafts, _) = plugin_mcp_drafts(&tree(&json!({"mcp": {"command":command}})), None);
            assert_eq!(
                drafts[0].warnings,
                [DraftWarning::NeedsRuntime {
                    command: command.into()
                }]
            );
        }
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
            ["same-name", "same-name-2", "same-name-3"]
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
    #[test]
    fn literal_secret_references_are_rejected_in_resolved_fields() {
        let (drafts, ignored) = plugin_mcp_drafts(
            &tree(&json!({
                "env": {"command":"run", "env":{"KEY":"secret:X"}},
                "header": {"url":"https://example.test", "headers":{"Authorization":"Bearer secret:X"}},
            "filtered": {"command":"run", "headers":{"X":"secret:X"}},
                "args": {"command":"run", "args":["secret:X"]}
            })),
            None,
        );
        assert_eq!(drafts.len(), 1);
        assert!(
            matches!(&drafts[0].server, McpServer::Stdio { args, .. } if args == &["secret:X"])
        );
        assert!(drafts[0].warnings.is_empty());
        assert_eq!(ignored.len(), 3);
        for item in ignored {
            assert!(matches!(item.part, PluginPart::McpServer { reason, .. }
                if reason == "refers to a Secret directly; plugins may only use ${VAR} placeholders"));
        }
    }

    #[test]
    fn placeholders_outside_resolved_fields_stay_literal() {
        let (drafts, ignored) = plugin_mcp_drafts(
            &tree(&json!({
                "local": {"command":"${BIN}", "args":["${ARG}"], "env":{"X":"x ${T}"}},
                "remote": {"url":"${URL}", "headers":{"X":"Bearer  ${T}", "Y":"${T} extra", "Z":"1a ${T}"}}
            })),
            None,
        );
        assert!(ignored.is_empty());
        assert!(
            matches!(&drafts[0].server, McpServer::Stdio { command, args, env }
            if command == "${BIN}" && args == &["${ARG}"] && env["X"] == "x ${T}")
        );
        assert!(matches!(&drafts[1].server, McpServer::Http { url, headers }
            if url == "${URL}" && headers["X"] == "Bearer  ${T}"
            && headers["Y"] == "${T} extra" && headers["Z"] == "1a ${T}"));
        for (draft, names) in drafts
            .iter()
            .zip([["BIN", "ARG", "T"].as_slice(), &["URL", "T"]])
        {
            assert_eq!(
                draft.warnings,
                names
                    .iter()
                    .map(|name| DraftWarning::Variable {
                        name: (*name).into()
                    })
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn invalid_placeholder_names_are_kept_without_echoing_them_in_warnings() {
        let limit = "A".repeat(64);
        for name in ["".into(), "INVALID NAME".into(), "A".repeat(65)] {
            let value = format!("${{{name}}}");
            let (drafts, _) = plugin_mcp_drafts(
                &tree(&json!({"mcp": {
                    "command":"run", "env":{"BAD":value, "GOOD":format!("${{{limit}}}")}
                }})),
                None,
            );
            assert!(matches!(&drafts[0].server, McpServer::Stdio { env, .. }
                if env["BAD"] == value && env["GOOD"] == format!("secret:{limit}")));
            assert_eq!(drafts[0].warnings.len(), 2);
            assert_eq!(
                drafts[0].warnings[0].message(),
                "Resolve invalid variable placeholder"
            );
        }
    }

    #[test]
    fn invalid_draft_names_are_slugged() {
        for (name, expected) in [
            (".", "mcp"),
            ("..", "--"),
            ("a/b", "a-b"),
            ("猫", "-"),
            ("", "mcp"),
        ] {
            let (drafts, _) = plugin_mcp_drafts(&tree(&json!({(name):{"command":"run"}})), None);
            assert_eq!(drafts[0].name, expected);
            assert!(valid_slug(&drafts[0].name));
        }
    }

    #[test]
    fn malformed_referenced_file_does_not_interrupt_manifest_array() {
        let mut tree = tree(&json!({"from_file":{"command":"run"}}));
        tree.insert("broken.json".into(), b"{".to_vec());
        let manifest =
            json!({"mcpServers":["broken.json", ".mcp.json", {"inline":{"command":"run"}}]});
        let (drafts, ignored) = plugin_mcp_drafts(&tree, Some(&manifest));
        assert!(ignored.is_empty());
        assert_eq!(
            drafts
                .iter()
                .map(|draft| draft.name.as_str())
                .collect::<Vec<_>>(),
            ["from_file", "inline"]
        );
    }

    #[test]
    fn non_object_servers_are_ignored_and_dropped_fields_are_reported() {
        let (drafts, ignored) = plugin_mcp_drafts(
            &tree(&json!({
                "invalid": false, "filtered": {"command":"run", "cwd":"./plugin"}
            })),
            None,
        );
        assert_eq!(ignored.len(), 1);
        assert!(
            matches!(&ignored[0].part, PluginPart::McpServer { name, reason }
            if name == "invalid" && reason == "invalid server configuration")
        );
        assert_eq!(drafts.len(), 1);
        assert_eq!(
            drafts[0].warnings[0].message(),
            "Some server configuration fields were omitted"
        );
    }
}
