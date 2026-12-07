use std::process::{Command, Stdio};

#[test]
fn bridge_subcommand_reads_shared_environment() {
    let run = |headers: &str| {
        Command::new(env!("CARGO_BIN_EXE_kotoyose-child-app"))
            .arg("mcp-bridge")
            .env(
                kotoyose_runtime::mcp_bridge::URL_ENV,
                "http://127.0.0.1:1/v1/mcp",
            )
            .env(kotoyose_runtime::mcp_bridge::HEADERS_ENV, headers)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    assert!(
        run(r#"{"Authorization":"Bearer test-token"}"#)
            .status
            .success()
    );
    assert!(!run("invalid headers").status.success());
}
