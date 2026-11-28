//! 検証済み宣言の公開型。

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

/// 宣言が検証を通らなかった理由。メッセージは入力の断片を含めない。
#[derive(Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct DeclarationError(String);

impl DeclarationError {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// データ宣言が使える driver。契約版はどちらも 1。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataDriver {
    CliAcp,
    CliPrint,
}

/// プラットフォームが宣言できる能力。`unrestricted` は sandbox の上位ではない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Read,
    Write,
    Mcp,
    Unrestricted,
}

impl Capability {
    pub(super) fn rank(self) -> u8 {
        match self {
            Self::Read => 0,
            Self::Write => 1,
            Self::Mcp => 2,
            Self::Unrestricted => 3,
        }
    }
}

/// 成果物の OS と CPU。キーは `linux-x64` の形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformKey {
    LinuxX64,
    LinuxArm64,
    WindowsX64,
    WindowsArm64,
    DarwinX64,
    DarwinArm64,
}

impl PlatformKey {
    pub(super) fn parse(key: &str) -> Option<Self> {
        Some(match key {
            "linux-x64" => Self::LinuxX64,
            "linux-arm64" => Self::LinuxArm64,
            "windows-x64" => Self::WindowsX64,
            "windows-arm64" => Self::WindowsArm64,
            "darwin-x64" => Self::DarwinX64,
            "darwin-arm64" => Self::DarwinArm64,
            _ => return None,
        })
    }

    pub(super) fn os(self) -> &'static str {
        match self {
            Self::LinuxX64 | Self::LinuxArm64 => "linux",
            Self::WindowsX64 | Self::WindowsArm64 => "windows",
            Self::DarwinX64 | Self::DarwinArm64 => "darwin",
        }
    }

    pub(super) fn arch(self) -> &'static str {
        match self {
            Self::LinuxX64 | Self::WindowsX64 | Self::DarwinX64 => "x64",
            Self::LinuxArm64 | Self::WindowsArm64 | Self::DarwinArm64 => "arm64",
        }
    }
}

/// 配布物の形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Raw,
    TarGz,
    Zip,
}

/// ログインの待ち方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginFlow {
    BrowserWait,
    PasteCode,
    DeviceCode,
}

/// print driver のプロンプトの渡し方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptVia {
    Argv,
    Stdin,
}

/// 1 プラットフォームのインストール pin。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPin {
    pub version: String,
    pub urls: Vec<String>,
    pub sha256: String,
    pub format: ArchiveFormat,
    pub binary: String,
    pub member: Option<String>,
    pub directory: Option<String>,
    pub entrypoint: Option<String>,
    pub entrypoint_args: Vec<String>,
}

/// プラットフォーム 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformPin {
    pub key: PlatformKey,
    pub os: String,
    pub arch: String,
    pub max_capability: Capability,
    pub install: InstallPin,
}

/// ACP の許可された argv。`env` は `cursor_login` のときだけ `NO_OPEN_BROWSER=1`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpBlock {
    pub read_argv: Option<Vec<String>>,
    pub write_argv: Option<Vec<String>>,
    pub unrestricted_argv: Option<Vec<String>>,
    pub placeholders: Vec<String>,
    pub mcp_guard: Option<String>,
    pub home_auth_methods: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// print driver の引数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintBlock {
    pub argv: Vec<String>,
    pub via: PromptVia,
    pub placeholders: Vec<String>,
}

/// Linux 上の Grok 隔離。存在する時点で private home は真。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub keep_home_env: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// login 操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginOperation {
    pub argv: Vec<String>,
    pub flow: LoginFlow,
    pub timeout_seconds: u32,
}

/// status 操作。`status --format json` は `isAuthenticated == true` を成功とする。
#[derive(Debug, Clone, PartialEq)]
pub struct StatusOperation {
    pub argv: Vec<String>,
    pub timeout_seconds: u32,
    pub signed_out_pattern: Option<String>,
    pub success_json_field: Option<String>,
    pub success_json_value: Option<Value>,
}

/// 検証済みの宣言。`sha256` は `document` の UTF-8 バイト列の SHA-256。
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderDeclaration {
    pub document: String,
    pub sha256: String,
    pub id: String,
    pub profile_id: String,
    pub aliases: Vec<String>,
    pub display_name: String,
    pub publisher: String,
    pub driver: DataDriver,
    pub contract_version: u32,
    pub version: String,
    pub platforms: Vec<PlatformPin>,
    pub download_hosts: Vec<String>,
    pub login_hosts: Vec<String>,
    pub runtime_hosts: Vec<String>,
    pub acp: Option<AcpBlock>,
    pub print: Option<PrintBlock>,
    pub isolation: Option<Isolation>,
    pub login: LoginOperation,
    pub status: StatusOperation,
    pub output_guard_env: Vec<String>,
    pub native_skill_layout: Option<String>,
}
