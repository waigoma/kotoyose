use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post, put};
use tower_http::trace::TraceLayer;

use crate::console;
use crate::routes::{admin_api, health, sessions};
use crate::state::AppState;

/// 管理 UI、管理 API、外部の読み取り API を一つのルータに束ねる。
pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .route("/v1/models", get(health::list_models))
        .route("/v1/sessions/export", get(sessions::export_sessions))
        .route("/v1/sessions", get(sessions::list_client_sessions))
        .route(
            "/v1/sessions/{*conversation_key}",
            get(sessions::client_session_detail),
        )
        .route(
            "/admin/login",
            get(console::login_page).post(console::login_submit),
        )
        .route("/admin/login/console.css", get(console::login_css))
        .route("/admin/logout", post(console::logout))
        .route("/admin/session", get(console::session_info))
        .route("/admin/ui", get(console::admin_ui))
        .route(
            "/admin/ui/console/{version}/{*path}",
            get(console::console_asset),
        )
        .route("/admin/sessions/title", put(sessions::put_session_title))
        .route("/admin/sessions", get(sessions::list_admin_sessions))
        .route(
            "/admin/sessions/{*conversation_key}",
            get(sessions::admin_session_detail),
        )
        .route("/admin/interactions", get(sessions::list_interactions))
        .route(
            "/admin/interactions/{id}",
            get(sessions::interaction_detail),
        )
        .route(
            "/admin/interactions/{id}/events",
            get(sessions::interaction_events),
        )
        .route("/admin/stats", get(sessions::stats))
        .route("/admin/stats/hourly", get(sessions::hourly_stats))
        .route("/admin/config", get(admin_api::get_config))
        .route("/admin/clients", get(admin_api::list_clients))
        .route(
            "/admin/clients/{name}",
            put(admin_api::put_client).delete(admin_api::delete_client),
        )
        .route(
            "/admin/api-keys",
            get(admin_api::list_keys).post(admin_api::create_key),
        )
        .route("/admin/api-keys/{name}/revoke", post(admin_api::revoke_key))
        .route("/admin/api-keys/{name}", delete(admin_api::delete_key))
        .route("/admin/secrets", get(admin_api::list_secrets))
        .route(
            "/admin/secrets/{name}",
            put(admin_api::put_secret).delete(admin_api::delete_secret),
        )
        .route(
            "/admin/provider-declarations",
            get(admin_api::list_declarations).post(admin_api::upload_declaration),
        )
        .route(
            "/admin/provider-declarations/bundled/{id}",
            post(admin_api::offer_bundled),
        )
        .route(
            "/admin/provider-declarations/{id}",
            delete(admin_api::delete_declaration),
        )
        .route("/admin/machine", get(admin_api::machine))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
