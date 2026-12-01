//! `kotoyose.provider-data/1` の構文解析とセキュリティ検証。
//!
//! 受理条件は `the provider declaration contract` に合わせる。`kotoyose.provider/1` は外部パッケージ用として拒否する。
//! ダイジェストは再シリアライズせず、渡された UTF-8 バイト列そのものの SHA-256 である。

mod model;
mod syntax;

pub use model::*;
use syntax::*;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub const SCHEMA: &str = "kotoyose.provider-data/1";
const MAX_DOCUMENT: usize = 16 * 1024;
const GROK_MCP_GUARD: &str = "grok_servers_updated_v1";
const GROK_SIGNED_OUT: &str = r"(?i)\bnot authenticated\b";
const GROK_NATIVE_SKILL: &str = "grok_agents_home_v1";
const GROK_LINUX_SKILL_VERSION: &str = "1.0.89";
const GROK_LINUX_SKILL_DIGEST: &str =
    "sha256:a3dface51d9bdc71fd121e0481dd02d9b46a721f7a6b892f756480e9666eba1f";

const ACP_SIMPLE: &[&str] = &["acp"];
const ACP_MODEL: &[&str] = &["acp", "--model", "{model}"];
const GROK_READ: &[&str] = &[
    "--sandbox",
    "read-only",
    "--permission-mode",
    "dontAsk",
    "--no-subagents",
    "--disable-web-search",
    "--tools",
    "Read,Grep,Glob",
    "--allow",
    "Read",
    "--allow",
    "Grep",
    "--allow",
    "Glob",
    "--deny",
    "Bash",
    "--deny",
    "Edit",
    "--deny",
    "Write",
    "--deny",
    "MCPTool",
    "agent",
    "--no-leader",
    "--model",
    "{model}",
    "stdio",
];
const GROK_UNRESTRICTED: &[&str] = &[
    "--no-subagents",
    "--disable-web-search",
    "agent",
    "--no-leader",
    "--model",
    "{model}",
    "stdio",
];
const GROK_WRITE: &[&str] = &[
    "--sandbox",
    "strict",
    "--no-subagents",
    "--disable-web-search",
    "agent",
    "--no-leader",
    "--model",
    "{model}",
    "stdio",
];
const AGY_USAGE: &[&str] = &["-p", "/usage", "--output-format", "json"];
const CLAUDE_LOGIN: &[&str] = &["auth", "login", "--claudeai"];
const CLAUDE_STATUS: &[&str] = &["auth", "status", "--json"];
const VERSION_ARGV: &[&str] = &["--version"];
const UPDATE_ARGV: &[&str] = &["update"];
const LOGIN_ARGVS: &[&[&str]] = &[
    AGY_USAGE,
    &["login"],
    &["login", "--device-auth"],
    CLAUDE_LOGIN,
];
const STATUS_ARGVS: &[&[&str]] = &[
    &["status", "--format", "json"],
    AGY_USAGE,
    &["status"],
    &["login", "status"],
    &["models"],
    CLAUDE_STATUS,
];
const PRINT_ARGV: &[&[&str]] = &[&["--", "{prompt}"], &["--prompt={prompt}"]];

const GROK_BUILD: &[u8] = include_bytes!("../../../assets/provider-declarations/grok-build.json");
const AGY_CLI: &[u8] = include_bytes!("../../../assets/provider-declarations/agy-cli.json");
const CURSOR_CLI: &[u8] = include_bytes!("../../../assets/provider-declarations/cursor-cli.json");
const CLAUDE_CLI: &[u8] = include_bytes!("../../../assets/provider-declarations/claude-cli.json");
const CODEX_CLI: &[u8] = include_bytes!("../../../assets/provider-declarations/codex-cli.json");

/// 宣言バイト列の SHA-256 を小文字 16 進で返す。
pub fn document_sha256(raw: &[u8]) -> String {
    hex::encode(Sha256::digest(raw))
}

/// 同梱の provider 宣言を検証して返す。同梱の原文が検証に失敗したときは panic する。
pub fn bundled_declarations() -> Vec<ProviderDeclaration> {
    [CLAUDE_CLI, CODEX_CLI, GROK_BUILD, AGY_CLI, CURSOR_CLI]
        .into_iter()
        .map(|raw| parse_declaration(raw).expect("bundled provider declaration"))
        .collect()
}

/// 宣言を検証して型にする。失敗時は宣言本文をエラーに載せない。
pub fn parse_declaration(raw: &[u8]) -> Result<ProviderDeclaration, DeclarationError> {
    let document = decode_document(raw)?;
    let body = parse_json(&document)?;
    check_depth(&body, 0)?;
    let driver = data_driver(driver_id(&body)?)?;
    let driver_fields: &[_] = match driver {
        DataDriver::CliAcp => &["acp"],
        DataDriver::CliPrint => &["print"],
        DataDriver::ClaudeNative | DataDriver::CodexNative => &[],
    };
    let map = object(
        &body,
        &[
            "schema",
            "identity",
            "driver",
            "platforms",
            "connection_kinds",
            "network",
            "operations",
        ]
        .into_iter()
        .chain(driver_fields.iter().copied())
        .collect::<Vec<_>>(),
        &[
            "output_guard_env",
            "child_turn",
            "isolation",
            "native_skill_layout",
        ],
    )?;
    if map["schema"].as_str() != Some(SCHEMA) {
        return Err(DeclarationError::new("unsupported declaration schema"));
    }
    if map
        .get("child_turn")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"skill_format": "none"}))
        != serde_json::json!({"skill_format": "none"})
    {
        return Err(DeclarationError::new(
            "data declarations cannot loosen the child turn contract",
        ));
    }
    let identity = parse_identity(&map["identity"])?;
    let contract_version = parse_contract(&map["driver"], driver)?;
    connection_kinds(&map["connection_kinds"])?;
    let network = parse_network(&map["network"])?;
    let platforms = parse_platforms(&map["platforms"], &network.download)?;
    let version = shared_version(&platforms)?;
    let operations = object(&map["operations"], &["login", "status"], &[])?;
    let (login, status) = parse_operations(operations, &network.login)?;
    let (acp, print) = match driver {
        DataDriver::CliAcp => (Some(parse_acp(&map["acp"])?), None),
        DataDriver::CliPrint => (None, Some(parse_print(&map["print"])?)),
        DataDriver::ClaudeNative | DataDriver::CodexNative => (None, None),
    };
    let isolation = match map.get("isolation") {
        Some(value) => Some(parse_isolation(value, acp.as_ref(), &platforms)?),
        None => None,
    };
    let native_skill_layout = native_layout(
        map.get("native_skill_layout"),
        &isolation,
        acp.as_ref(),
        &version,
        &platforms,
    )?;
    enforce_capabilities(
        driver,
        acp.as_ref(),
        &login,
        &status,
        &isolation,
        &platforms,
    )?;
    let output_guard_env = match map.get("output_guard_env") {
        Some(value) => array(value, 16, 0, env_name)?,
        None => Vec::new(),
    };
    Ok(ProviderDeclaration {
        document,
        sha256: document_sha256(raw),
        id: identity.id,
        profile_id: identity.profile_id,
        aliases: identity.aliases,
        display_name: identity.display_name,
        publisher: identity.publisher,
        driver,
        contract_version,
        version,
        platforms,
        download_hosts: network.download,
        login_hosts: network.login,
        runtime_hosts: network.runtime,
        acp,
        print,
        isolation,
        login,
        status,
        output_guard_env,
        native_skill_layout,
    })
}

struct Identity {
    id: String,
    profile_id: String,
    aliases: Vec<String>,
    display_name: String,
    publisher: String,
}

struct Network {
    download: Vec<String>,
    login: Vec<String>,
    runtime: Vec<String>,
}

fn decode_document(raw: &[u8]) -> Result<String, DeclarationError> {
    if raw.is_empty() || raw.len() > MAX_DOCUMENT {
        return Err(DeclarationError::new("invalid declaration size"));
    }
    let document = std::str::from_utf8(raw)
        .map_err(|_| DeclarationError::new("invalid declaration JSON"))?
        .to_owned();
    reject_duplicate_keys(&document)?;
    Ok(document)
}

fn parse_json(document: &str) -> Result<Value, DeclarationError> {
    serde_json::from_str(document).map_err(|_| DeclarationError::new("invalid declaration JSON"))
}

fn driver_id(body: &Value) -> Result<&str, DeclarationError> {
    body.get("driver")
        .and_then(|driver| driver.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| DeclarationError::new("unsupported data driver contract"))
}

fn data_driver(id: &str) -> Result<DataDriver, DeclarationError> {
    match id {
        "cli.acp" => Ok(DataDriver::CliAcp),
        "cli.print" => Ok(DataDriver::CliPrint),
        "claude.agent-sdk" => Ok(DataDriver::ClaudeNative),
        "codex.app-server" => Ok(DataDriver::CodexNative),
        _ => Err(DeclarationError::new("unsupported data driver contract")),
    }
}

fn parse_contract(value: &Value, driver: DataDriver) -> Result<u32, DeclarationError> {
    let map = object(value, &["id", "contract_version"], &[])?;
    if map["id"].as_str() != Some(driver.as_str())
        || strict_u64(&map["contract_version"]) != Some(1)
    {
        return Err(DeclarationError::new("unsupported data driver contract"));
    }
    Ok(1)
}

fn connection_kinds(value: &Value) -> Result<(), DeclarationError> {
    if exactly(Some(value), &["subscription"]) {
        Ok(())
    } else {
        Err(DeclarationError::new("unsupported data connection kind"))
    }
}

fn parse_identity(value: &Value) -> Result<Identity, DeclarationError> {
    let map = object(
        value,
        &["id", "profile_id", "display_name", "publisher"],
        &["aliases"],
    )?;
    let aliases = match map.get("aliases") {
        Some(value) => array(value, 8, 0, identifier)?,
        None => Vec::new(),
    };
    Ok(Identity {
        id: identifier(&map["id"])?,
        profile_id: identifier(&map["profile_id"])?,
        aliases,
        display_name: display_text(&map["display_name"])?,
        publisher: display_text(&map["publisher"])?,
    })
}

fn parse_network(value: &Value) -> Result<Network, DeclarationError> {
    let map = object(
        value,
        &["download_hosts", "login_hosts", "runtime_hosts"],
        &[],
    )?;
    Ok(Network {
        download: array(&map["download_hosts"], 16, 0, hostname)?,
        login: array(&map["login_hosts"], 16, 0, hostname)?,
        runtime: array(&map["runtime_hosts"], 16, 0, hostname)?,
    })
}

fn parse_platforms(
    value: &Value,
    download_hosts: &[String],
) -> Result<Vec<PlatformPin>, DeclarationError> {
    let Some(rows) = value.as_object() else {
        return Err(DeclarationError::new("unsupported artifact platform"));
    };
    if rows.is_empty() || rows.keys().any(|key| PlatformKey::parse(key).is_none()) {
        return Err(DeclarationError::new("unsupported artifact platform"));
    }
    let mut platforms = Vec::with_capacity(rows.len());
    for (key, row) in rows {
        let key = PlatformKey::parse(key).expect("platform key checked");
        let map = object(row, &["max_capability"], &["install", "official_installer"])?;
        let max_capability = parse_capability(key, &map["max_capability"])?;
        let official_installer = map
            .get("official_installer")
            .map(|value| parse_official_installer(value, key, download_hosts))
            .transpose()?;
        let install = map
            .get("install")
            .map(|value| parse_install(value, key, download_hosts))
            .transpose()?;
        if official_installer.is_none() && install.is_none() {
            return Err(DeclarationError::new(
                "platform requires an installation method",
            ));
        }
        platforms.push(PlatformPin {
            os: key.os().to_owned(),
            arch: key.arch().to_owned(),
            key,
            max_capability,
            official_installer,
            install,
        });
    }
    Ok(platforms)
}

fn parse_capability(key: PlatformKey, value: &Value) -> Result<Capability, DeclarationError> {
    let name = value.as_str();
    if key == PlatformKey::WindowsX64 {
        if name != Some("unrestricted") {
            return Err(DeclarationError::new(
                "Windows x64 requires unrestricted capability",
            ));
        }
        return Ok(Capability::Unrestricted);
    }
    if matches!(key, PlatformKey::WindowsArm64) || !matches!(name, Some("read" | "write" | "mcp")) {
        return Err(DeclarationError::new(
            "unsupported capability for this platform",
        ));
    }
    Ok(match name {
        Some("read") => Capability::Read,
        Some("write") => Capability::Write,
        _ => Capability::Mcp,
    })
}

fn parse_official_installer(
    value: &Value,
    key: PlatformKey,
    download_hosts: &[String],
) -> Result<OfficialInstaller, DeclarationError> {
    let map = object(
        value,
        &["shell", "url", "binary_name", "binary_paths"],
        &["version_argv", "update_argv"],
    )?;
    let shell = if key == PlatformKey::WindowsX64 {
        InstallerShell::Powershell
    } else {
        InstallerShell::Bash
    };
    if map["shell"].as_str() != Some(shell.as_str()) {
        return Err(DeclarationError::new(
            "unsupported official installer shell for platform",
        ));
    }
    Ok(OfficialInstaller {
        shell,
        url: official_installer_url(&map["url"], download_hosts)?,
        binary_name: official_binary_name(&map["binary_name"])?,
        binary_paths: array(&map["binary_paths"], 8, 1, |item| {
            official_binary_path(item, shell)
        })?,
        version_argv: optional_argv(map, "version_argv", &[VERSION_ARGV])?
            .unwrap_or_else(|| VERSION_ARGV.iter().map(|arg| (*arg).to_owned()).collect()),
        update_argv: optional_argv(map, "update_argv", &[UPDATE_ARGV])?,
    })
}

fn parse_install(
    value: &Value,
    key: PlatformKey,
    download_hosts: &[String],
) -> Result<InstallPin, DeclarationError> {
    let map = object(
        value,
        &["version", "urls", "sha256", "format", "binary"],
        &["member", "directory", "entrypoint", "entrypoint_args"],
    )?;
    let format = match map["format"].as_str() {
        Some("raw") => ArchiveFormat::Raw,
        Some("tar.gz") => ArchiveFormat::TarGz,
        Some("zip") => ArchiveFormat::Zip,
        _ => return Err(DeclarationError::new("unsupported artifact layout")),
    };
    let has_member = map.contains_key("member");
    let has_directory = map.contains_key("directory");
    let has_entrypoint = map.contains_key("entrypoint");
    let has_args = map.contains_key("entrypoint_args");
    let layout_ok = match format {
        ArchiveFormat::Raw => !has_member && !has_directory && !has_entrypoint && !has_args,
        ArchiveFormat::TarGz | ArchiveFormat::Zip => {
            (has_member && !has_directory && !has_entrypoint && !has_args)
                || (!has_member && has_directory && has_entrypoint)
        }
    };
    if !layout_ok {
        return Err(DeclarationError::new("unsupported artifact layout"));
    }
    let binary = if key.os() == "windows" {
        text(&map["binary"], 52)?
    } else {
        identifier(&map["binary"])?
    };
    if key.os() == "windows" {
        let executable = if format == ArchiveFormat::Zip {
            map.get("entrypoint").and_then(Value::as_str).unwrap_or("")
        } else {
            binary.as_str()
        };
        let zip_without_directory = format == ArchiveFormat::Zip && !has_directory;
        if !matches!(format, ArchiveFormat::Raw | ArchiveFormat::Zip)
            || zip_without_directory
            || !EXE_NAME.is_match(executable)
            || RESERVED_EXE.is_match(executable)
        {
            return Err(DeclarationError::new(
                "Windows artifacts require a raw or zip EXE with an ordinary filename",
            ));
        }
    }
    let member = optional_path(map, "member")?;
    let directory = optional_path(map, "directory")?;
    let entrypoint = optional_path(map, "entrypoint")?;
    let entrypoint_args = match map.get("entrypoint_args") {
        Some(value) => array(value, 4, 0, artifact_path)?,
        None => Vec::new(),
    };
    Ok(InstallPin {
        version: release_version(&map["version"])?,
        urls: array(&map["urls"], 4, 1, |item| install_url(item, download_hosts))?,
        sha256: sha256_hex(&map["sha256"])?,
        format,
        binary,
        member,
        directory,
        entrypoint,
        entrypoint_args,
    })
}

fn shared_version(platforms: &[PlatformPin]) -> Result<String, DeclarationError> {
    let mut versions = platforms
        .iter()
        .filter_map(|platform| platform.install.as_ref())
        .map(|pin| pin.version.as_str());
    let version = versions.next().unwrap_or("official");
    if versions.any(|other| other != version) {
        return Err(DeclarationError::new(
            "platforms must share an exact release version",
        ));
    }
    Ok(version.to_owned())
}

fn parse_operations(
    operations: &Map<String, Value>,
    login_hosts: &[String],
) -> Result<(LoginOperation, StatusOperation), DeclarationError> {
    let login = object(
        &operations["login"],
        &["argv", "timeout_seconds"],
        &["flow"],
    )?;
    let status = object(
        &operations["status"],
        &["argv", "timeout_seconds"],
        &["signed_out_pattern"],
    )?;
    let login_argv = exact_argv(&login["argv"], LOGIN_ARGVS, &[])?;
    let status_argv = exact_argv(&status["argv"], STATUS_ARGVS, &[])?;
    let flow_name = match login.get("flow") {
        None => "browser_wait",
        Some(value) => value
            .as_str()
            .ok_or_else(|| DeclarationError::new("unsupported declaration login flow"))?,
    };
    let claude_login = same_argv(&login_argv, CLAUDE_LOGIN);
    let agy_paste =
        flow_name == "paste_code" && same_argv(&login_argv, AGY_USAGE) && !login_hosts.is_empty();
    let device = flow_name == "device_code"
        && same_argv(&login_argv, &["login", "--device-auth"])
        && !login_hosts.is_empty();
    let valid_flow = if claude_login {
        matches!(flow_name, "browser_wait" | "paste_code") && !login_hosts.is_empty()
    } else {
        flow_name == "browser_wait" || agy_paste || device
    };
    if !valid_flow {
        return Err(DeclarationError::new("unsupported declaration login flow"));
    }
    let flow = match flow_name {
        "paste_code" => LoginFlow::PasteCode,
        "device_code" => LoginFlow::DeviceCode,
        _ => LoginFlow::BrowserWait,
    };
    let signed_out_pattern = match status.get("signed_out_pattern") {
        Some(value) => {
            let pattern = text(value, 120)?;
            if !same_argv(&status_argv, &["models"]) || pattern != GROK_SIGNED_OUT {
                return Err(DeclarationError::new(
                    "unsupported declaration signed-out pattern",
                ));
            }
            Some(pattern)
        }
        None => None,
    };
    let cursor_json = same_argv(&status_argv, &["status", "--format", "json"]);
    let (success_json_field, success_json_value) = if same_argv(&status_argv, CLAUDE_STATUS) {
        (Some("loggedIn".to_owned()), Some(Value::Bool(true)))
    } else if agy_paste {
        (
            Some("status".to_owned()),
            Some(serde_json::json!("SUCCESS")),
        )
    } else if cursor_json {
        (
            Some("isAuthenticated".to_owned()),
            Some(serde_json::json!(true)),
        )
    } else {
        (None, Some(serde_json::json!("SUCCESS")))
    };
    let login_limit = if flow == LoginFlow::DeviceCode
        || (flow == LoginFlow::BrowserWait && same_argv(&login_argv, &["login"]) && cursor_json)
    {
        300
    } else {
        120
    };
    Ok((
        LoginOperation {
            argv: login_argv,
            flow,
            timeout_seconds: timeout("login", &login["timeout_seconds"], login_limit)?,
        },
        StatusOperation {
            argv: status_argv,
            timeout_seconds: timeout("status", &status["timeout_seconds"], 120)?,
            signed_out_pattern,
            success_json_field,
            success_json_value,
        },
    ))
}

fn parse_acp(value: &Value) -> Result<AcpBlock, DeclarationError> {
    let map = object(
        value,
        &["placeholders"],
        &[
            "argv",
            "write_argv",
            "unrestricted_argv",
            "mcp_guard",
            "home_auth_methods",
        ],
    )?;
    let home_auth_methods = parse_home_auth(map.get("home_auth_methods"))?;
    let env = if home_auth_methods
        .iter()
        .any(|method| method == "cursor_login")
    {
        vec![("NO_OPEN_BROWSER".to_owned(), "1".to_owned())]
    } else {
        Vec::new()
    };
    let read_argv = optional_argv(map, "argv", &[ACP_SIMPLE, ACP_MODEL, GROK_READ])?;
    let write_argv = optional_argv(map, "write_argv", &[GROK_WRITE])?;
    let unrestricted_argv = optional_argv(
        map,
        "unrestricted_argv",
        &[GROK_UNRESTRICTED, ACP_SIMPLE, ACP_MODEL],
    )?;
    let uses_model = [&read_argv, &write_argv, &unrestricted_argv]
        .into_iter()
        .any(|argv| {
            argv.as_ref()
                .is_some_and(|tokens| tokens.iter().any(|token| token == "{model}"))
        });
    let simple = |argv: &Option<Vec<String>>| {
        argv.as_ref()
            .is_none_or(|tokens| same_argv(tokens, ACP_SIMPLE))
    };
    let contract_ok = if uses_model {
        exactly(map.get("placeholders"), &["model"])
    } else {
        (read_argv.is_some() || unrestricted_argv.is_some())
            && simple(&read_argv)
            && simple(&unrestricted_argv)
            && exactly(map.get("placeholders"), &[])
            && !map.contains_key("write_argv")
    };
    if !contract_ok {
        return Err(DeclarationError::new(
            "acp placeholders do not match the driver contract",
        ));
    }
    let mcp_guard = match map.get("mcp_guard") {
        Some(guard) if guard.as_str() == Some(GROK_MCP_GUARD) => Some(GROK_MCP_GUARD.to_owned()),
        Some(_) => {
            return Err(DeclarationError::new("unsupported ACP mcp_guard"));
        }
        None => None,
    };
    Ok(AcpBlock {
        read_argv,
        write_argv,
        unrestricted_argv,
        placeholders: owned_strings(&map["placeholders"]),
        mcp_guard,
        home_auth_methods,
        env,
    })
}

fn parse_home_auth(value: Option<&Value>) -> Result<Vec<String>, DeclarationError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(DeclarationError::new("unsupported ACP home_auth_methods"));
    };
    if items.is_empty() || items.len() > 4 {
        return Err(DeclarationError::new("unsupported ACP home_auth_methods"));
    }
    let methods = items
        .iter()
        .map(|item| text(item, 120))
        .collect::<Result<Vec<_>, _>>()?;
    let unique = methods.iter().collect::<BTreeSet<_>>().len() == methods.len();
    if !unique || methods.iter().any(|method| method != "cursor_login") {
        return Err(DeclarationError::new("unsupported ACP home_auth_methods"));
    }
    Ok(methods)
}

fn parse_print(value: &Value) -> Result<PrintBlock, DeclarationError> {
    let map = object(
        value,
        &["argv", "placeholders"],
        &["parser", "mode", "prompt"],
    )?;
    if present_not(map, "parser", "text") || present_not(map, "mode", "read") {
        return Err(DeclarationError::new(
            "print data declarations are read-only text in this stage",
        ));
    }
    if !exactly(map.get("placeholders"), &["prompt"]) {
        return Err(DeclarationError::new(
            "print placeholders do not match the driver contract",
        ));
    }
    let via = match map.get("prompt") {
        None => PromptVia::Argv,
        Some(value) => match value.as_str() {
            Some("argv") => PromptVia::Argv,
            Some("stdin") => PromptVia::Stdin,
            _ => return Err(DeclarationError::new("unsupported print prompt transport")),
        },
    };
    Ok(PrintBlock {
        argv: print_arguments(&map["argv"], via == PromptVia::Stdin)?,
        via,
        placeholders: vec!["prompt".to_owned()],
    })
}

fn parse_isolation(
    value: &Value,
    acp: Option<&AcpBlock>,
    platforms: &[PlatformPin],
) -> Result<Isolation, DeclarationError> {
    let map = object(value, &["private_home", "keep_home_env", "env"], &[])?;
    let read = acp.and_then(|block| block.read_argv.as_ref());
    let unrestricted = acp.and_then(|block| block.unrestricted_argv.as_ref());
    let keep = map["keep_home_env"].as_array();
    let keep_ok =
        keep.is_some_and(|items| items.len() == 1 && items[0].as_str() == Some("GROK_HOME"));
    let env = string_map(&map["env"])?;
    let bad_platform = platforms
        .iter()
        .any(|row| row.os != "linux" && row.max_capability != Capability::Unrestricted);
    if read.is_some_and(|argv| !same_argv(argv, GROK_READ))
        || (read.is_none() && unrestricted.is_none())
        || bad_platform
        || map["private_home"] != Value::Bool(true)
        || !keep_ok
        || env != grok_env()
    {
        return Err(DeclarationError::new("unsupported declaration isolation"));
    }
    Ok(Isolation {
        keep_home_env: vec!["GROK_HOME".to_owned()],
        env,
    })
}

fn native_layout(
    value: Option<&Value>,
    isolation: &Option<Isolation>,
    acp: Option<&AcpBlock>,
    version: &str,
    platforms: &[PlatformPin],
) -> Result<Option<String>, DeclarationError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let layout = value.as_str().unwrap_or("");
    let read_ok = acp
        .and_then(|block| block.read_argv.as_ref())
        .is_some_and(|argv| same_argv(argv, GROK_READ));
    let artifact_ok = platforms.iter().any(|row| {
        row.key == PlatformKey::LinuxX64
            && row.install.as_ref().is_some_and(|pin| {
                pin.format == ArchiveFormat::Raw
                    && format!("sha256:{}", pin.sha256) == GROK_LINUX_SKILL_DIGEST
            })
    });
    if layout != GROK_NATIVE_SKILL
        || isolation.is_none()
        || !read_ok
        || version != GROK_LINUX_SKILL_VERSION
        || !artifact_ok
    {
        return Err(DeclarationError::new(
            "unsupported native_skill_layout for this driver and artifact",
        ));
    }
    Ok(Some(layout.to_owned()))
}

fn enforce_capabilities(
    driver: DataDriver,
    acp: Option<&AcpBlock>,
    login: &LoginOperation,
    status: &StatusOperation,
    isolation: &Option<Isolation>,
    platforms: &[PlatformPin],
) -> Result<(), DeclarationError> {
    if matches!(driver, DataDriver::ClaudeNative | DataDriver::CodexNative) {
        return Ok(());
    }
    if driver == DataDriver::CliAcp {
        let any_read = platforms
            .iter()
            .any(|row| supports(row.max_capability, Capability::Read));
        let has_read = acp.and_then(|block| block.read_argv.as_ref()).is_some();
        if any_read != has_read {
            return Err(DeclarationError::new(
                "ACP argv must be declared for read-capable platforms",
            ));
        }
    }
    let write_argv = acp.and_then(|block| block.write_argv.as_ref());
    let unrestricted_argv = acp.and_then(|block| block.unrestricted_argv.as_ref());
    let mcp_guard = acp.and_then(|block| block.mcp_guard.as_deref());
    if platforms
        .iter()
        .any(|row| supports(row.max_capability, Capability::Write))
        && write_argv.is_none()
    {
        return Err(DeclarationError::new(
            "write capability requires a sandboxed ACP write_argv",
        ));
    }
    if write_argv.is_some() && isolation.is_none() {
        return Err(DeclarationError::new(
            "ACP write_argv requires Grok isolation on Linux",
        ));
    }
    if platforms
        .iter()
        .any(|row| supports(row.max_capability, Capability::Mcp))
        && mcp_guard.is_none()
    {
        return Err(DeclarationError::new(
            "MCP capability requires a validated ACP mcp_guard",
        ));
    }
    if platforms
        .iter()
        .any(|row| supports(row.max_capability, Capability::Unrestricted))
    {
        let Some(argv) = unrestricted_argv else {
            return Err(DeclarationError::new(
                "unrestricted requires validated ACP argv",
            ));
        };
        if same_argv(argv, GROK_UNRESTRICTED)
            && (isolation.is_none()
                || mcp_guard.is_none()
                || !same_argv(&login.argv, &["login", "--device-auth"])
                || login.flow != LoginFlow::DeviceCode
                || status.signed_out_pattern.as_deref() != Some(GROK_SIGNED_OUT))
        {
            return Err(DeclarationError::new(
                "unrestricted requires Grok device login, isolation, and mcp_guard",
            ));
        }
    } else if unrestricted_argv.is_some() {
        return Err(DeclarationError::new(
            "ACP unrestricted_argv requires a Windows x64 artifact",
        ));
    }
    if mcp_guard.is_some() && write_argv.is_none() && unrestricted_argv.is_none() {
        return Err(DeclarationError::new(
            "ACP mcp_guard requires a sandboxed ACP write_argv",
        ));
    }
    Ok(())
}

fn supports(maximum: Capability, requested: Capability) -> bool {
    match (maximum, requested) {
        (Capability::Unrestricted, Capability::Unrestricted) => true,
        (Capability::Unrestricted, _) | (_, Capability::Unrestricted) => false,
        (maximum, requested) => requested.rank() <= maximum.rank(),
    }
}

fn grok_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for source in ["CLAUDE", "CURSOR", "CODEX"] {
        for feature in ["HOOKS", "MCPS", "SKILLS", "RULES", "AGENTS"] {
            env.insert(format!("GROK_{source}_{feature}_ENABLED"), "0".to_owned());
        }
    }
    env
}
