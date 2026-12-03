//! 実機の ACP CLI へ探索を流す手動確認。prompt は送らない。
//! `cargo test -p kotoyose-server --test acp_discovery_live -- --ignored --nocapture`
//! 設定は `KOTOYOSE_LIVE_CONFIG` (既定は ~/programming/agent-harness-server/config.yml)。接続の定義は表示しない。
use kotoyose_domain::{ConfigV2, Driver, Placement, resolve::provider_key};
use kotoyose_runtime::RuntimeDispatcher;

#[tokio::test]
#[ignore = "starts the real agent CLIs on this machine"]
async fn real_agents_report_models_and_thought_levels() {
    let path = std::env::var("KOTOYOSE_LIVE_CONFIG").unwrap_or_else(|_| {
        format!(
            "{}/programming/agent-harness-server/config.yml",
            std::env::var("HOME").unwrap()
        )
    });
    let config = ConfigV2::from_yaml_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let runtime = RuntimeDispatcher::with_host_acp_discovery();
    for name in ["antigravity-cli", "cursor-cli", "grok-cli"] {
        let connection = &config.connections[name];
        assert_eq!(connection.driver, Driver::Acp);
        assert_eq!(connection.on, Placement::Local);
        let provider = provider_key(connection);
        let hint = kotoyose_domain::bundled_catalog()
            .iter()
            .find(|entry| kotoyose_domain::models::normalize_provider(&entry.provider) == provider)
            .map(|entry| entry.model.clone())
            .unwrap_or_default();
        let started = std::time::Instant::now();
        let result = runtime
            .discover_with_declarations(connection, &hint, &[])
            .await;
        println!("== {name} ({provider}) in {:?}", started.elapsed());
        match result {
            Ok(catalog) => {
                println!("models ({}):", catalog.models.len());
                for model in &catalog.models {
                    println!("  {} | {}", model.id, model.label);
                }
                for (model, levels) in &catalog.model_thought_levels {
                    let ids: Vec<_> = levels.iter().map(|l| l.id.as_str()).collect();
                    println!("  levels of {model}: {ids:?}");
                }
                println!("thought levels ({}):", catalog.thought_levels.len());
                for level in &catalog.thought_levels {
                    println!("  {} | {}", level.id, level.label);
                }
            }
            Err(error) => println!("error: {error}"),
        }
    }
}
