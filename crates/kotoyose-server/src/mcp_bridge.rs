//! サーバーの MCP bridge エントリーポイント。

/// 環境変数から設定を読み、標準入出力と HTTP MCP を中継する。
pub async fn run_from_env() -> anyhow::Result<()> {
    Ok(kotoyose_runtime::mcp_bridge::run_from_env().await?)
}
