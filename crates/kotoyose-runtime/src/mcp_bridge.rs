use std::sync::OnceLock;

pub const URL_ENV: &str = "KOTOYOSE_MCP_BRIDGE_URL";
pub const HEADERS_ENV: &str = "KOTOYOSE_MCP_BRIDGE_HEADERS";

static COMMAND: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_bridge_command(command: Vec<String>) -> Result<(), Vec<String>> {
    COMMAND.set(command)
}

pub fn bridge_command() -> Option<&'static [String]> {
    COMMAND.get().map(Vec::as_slice)
}
