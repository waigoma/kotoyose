use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use kotoyose_domain::{Alias, AuthConfig, ConfigV2, Connection, Driver, Placement};
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::StoragePool;
use serde_json::json;
use std::collections::HashMap;
use tower::ServiceExt;

#[tokio::test]
async fn host_acp_uses_current_offered_declaration_before_bundled() {
    for placement in [Placement::Local, Placement::Isolated] {
        let mut config = ConfigV2::default();
        config.connections.insert(
            "local".into(),
            Connection {
                driver: Driver::Acp,
                provider: Some("cursor".into()),
                auth: AuthConfig::LocalLlm {
                    base_url: "http://localhost:9".into(),
                },
                on: placement,
                data_policy: Default::default(),
                show_quota: false,
            },
        );
        config.aliases.insert(
            "fast".into(),
            Alias {
                connection: "local".into(),
                model: "alias-model".into(),
                ..Default::default()
            },
        );
        let state = AppState::with_drivers(
            config,
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", None),
            None,
            HashMap::new(),
        );
        let mut offered = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|d| d.id == "cursor-cli")
            .unwrap();
        // Bundled の argv を使うと executable 探索へ進むため、このエラーは Host 宣言優先の証拠になる。
        offered.acp.as_mut().unwrap().read_argv = None;
        // AppState 構築後の宣言更新も次の turn に反映する。
        *state.declarations.write().await = vec![offered];
        let response = build_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("http://localhost/admin/chat/completions")
                    .header("origin", "http://localhost")
                    .header("x-kotoyose-admin", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "model": "fast", "messages": [{"role": "user", "content": "hi"}]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = std::str::from_utf8(&body).unwrap();
        assert!(
            body.contains("provider declaration has no ACP argv for surface Read"),
            "{body}"
        );
    }
}
