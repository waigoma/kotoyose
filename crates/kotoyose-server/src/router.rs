use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{MethodRouter, delete, get, post, put};
use tower_http::trace::TraceLayer;

use crate::console;
use crate::routes::{
    admin_api, admin_components, admin_crud, admin_library, admin_login, admin_mcp,
    admin_providers, admin_skill_limits, admin_sources, chat, children, declaration_bump, folders,
    health, mcp_server, projects, session_settings, sessions, sessions_continue, tags,
};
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
        .route("/admin/login/favicon.svg", get(console::login_favicon))
        .route("/admin/logout", post(console::logout))
        .route("/admin/session", get(console::session_info))
        .route("/admin/ui", get(console::admin_ui))
        .route(
            "/admin/ui/console/{version}/{*path}",
            get(console::console_asset),
        )
        .route(
            "/admin/sessions/settings",
            admin_session().put(session_settings::put_session_settings),
        )
        .route(
            "/admin/sessions/title",
            admin_session().put(sessions::put_session_title),
        )
        .route("/admin/sessions", get(sessions::list_admin_sessions))
        .route("/admin/sessions/{*conversation_key}", admin_session())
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
        .route(
            "/admin/host-update",
            get(crate::routes::admin_host_update::view),
        )
        .route(
            "/admin/host-update/check",
            post(crate::routes::admin_host_update::check),
        )
        .route(
            "/admin/host-update/download",
            post(crate::routes::admin_host_update::download),
        )
        .route(
            "/admin/host-update/apply",
            post(crate::routes::admin_host_update::apply),
        )
        .route(
            "/admin/host-update/cancel",
            post(crate::routes::admin_host_update::cancel),
        )
        .route(
            "/v1/mcp",
            post(mcp_server::post)
                .get(mcp_server::method_not_allowed)
                .layer(DefaultBodyLimit::max(
                    kotoyose_protocol::delegation_relay::MAX_BODY,
                )),
        )
        .route("/v1/chat/completions", post(chat::client))
        .route("/admin/chat/completions", post(chat::admin))
        .route(
            "/admin/chat/conversation-agents/{*conversation_key}",
            get(crate::routes::chat_agents::conversation),
        )
        .route(
            "/admin/chat/agents",
            get(crate::routes::chat_agents::summary),
        )
        .route(
            "/admin/chat/agents/{task_id}/cancel",
            post(crate::routes::chat_agents::cancel),
        )
        .route("/admin/chat/turns", get(crate::routes::turns::list))
        .route(
            "/admin/chat/turns/{turn_id}/events",
            get(crate::routes::turns::events),
        )
        .route(
            "/admin/chat/turns/{turn_id}/cancel",
            post(crate::routes::turns::cancel),
        )
        .route("/v1/chat/approvals/{id}", post(chat::client_approval))
        .route("/admin/chat/approvals/{id}", post(chat::admin_approval))
        .route("/v1/sessions/continue", post(sessions_continue::client))
        .route(
            "/admin/sessions/continue",
            admin_session().post(sessions_continue::admin),
        )
        .route(
            "/admin/sessions/handoff-preview",
            admin_session().post(sessions_continue::preview),
        )
        .route(
            "/admin/session-handoffs/tail",
            get(sessions::admin_handoff_tail),
        )
        .route("/child/ws", get(children::websocket))
        .route("/admin/children", get(children::list))
        .route("/admin/children/enroll", post(children::enroll))
        .route("/admin/children/{name}", delete(children::delete))
        .route(
            "/admin/children/{name}/home-folders",
            get(folders::list_child_home),
        )
        .route("/admin/children/{name}/status", post(children::command))
        .route("/admin/children/{name}/collect", post(children::command))
        .route(
            "/admin/children/{name}/push-declarations",
            post(children::command),
        )
        .route("/admin/pools/state", get(admin_crud::pool_state))
        .route("/admin/reload", post(admin_crud::reload))
        .route("/admin/browse", get(admin_crud::browse))
        .route("/admin/imports/run", post(admin_crud::imports))
        .route(
            "/admin/provider-declarations/{id}/bump-version",
            post(declaration_bump::bump),
        )
        .route("/admin/connections", get(admin_providers::connections))
        .route(
            "/admin/connections/{name}",
            put(admin_providers::put_connection)
                .post(admin_providers::put_connection)
                .delete(admin_crud::delete_connection),
        )
        .route(
            "/admin/connections/{name}/probe",
            post(admin_providers::probe),
        )
        .route(
            "/admin/connections/{name}/refresh",
            post(admin_providers::probe),
        )
        .route("/admin/connections/{name}/login", post(admin_login::start))
        .route(
            "/admin/connections/{name}/login/{session_id}",
            get(admin_login::get).delete(admin_login::cancel),
        )
        .route(
            "/admin/connections/{name}/login/{session_id}/code",
            post(admin_login::code),
        )
        .route("/admin/connections/refresh", post(admin_providers::refresh))
        .route("/admin/tools", get(admin_providers::tools))
        .route(
            "/admin/settings/skill-limits",
            get(admin_skill_limits::get).put(admin_skill_limits::put),
        )
        .route(
            "/admin/settings/provider-order",
            put(admin_providers::put_settings),
        )
        .route("/admin/models", get(admin_crud::models))
        .route("/admin/models/refresh", post(crate::model_listing::refresh))
        .route(
            "/admin/models/{model_ref}",
            get(admin_crud::get_model)
                .put(admin_crud::put_model)
                .delete(admin_crud::delete_model),
        )
        .route("/admin/toolsets", get(admin_crud::toolsets))
        .route(
            "/admin/toolsets/{name}",
            put(admin_crud::put_toolset).delete(admin_crud::delete_toolset),
        )
        .route("/admin/components/catalog", get(admin_components::catalog))
        .route("/admin/places", get(admin_crud::places))
        .route(
            "/admin/places/{name}",
            put(admin_crud::put_place).delete(admin_crud::delete_place),
        )
        // 同じ位置のパラメータは `{name}` に揃える (ルータはパラメータ名の衝突を拒否する)。
        .route(
            "/admin/places/{name}/folders",
            get(folders::list).post(folders::create),
        )
        .route("/admin/places/{name}/folders/recent", get(folders::recent))
        .route("/admin/tags", get(tags::list))
        .route("/admin/tags/{kind}/{name}", put(tags::put))
        .route("/admin/projects", get(projects::list))
        .route(
            "/admin/projects/{name}",
            put(projects::put).delete(projects::delete),
        )
        .route("/admin/aliases", get(admin_crud::aliases))
        .route(
            "/admin/aliases/{name}",
            put(admin_crud::put_alias).delete(admin_crud::delete_alias),
        )
        .route("/admin/pools", get(admin_crud::pools))
        .route(
            "/admin/pools/{name}",
            put(admin_crud::put_pool).delete(admin_crud::delete_pool),
        )
        .route(
            "/admin/sources",
            get(admin_sources::list).post(admin_sources::install),
        )
        .route("/admin/sources/catalog", post(admin_sources::catalog))
        .route("/admin/sources/preview", post(admin_sources::preview))
        .route("/admin/sources/check", post(admin_sources::check_all))
        .route("/admin/sources/{id}", delete(admin_sources::forget))
        .route("/admin/sources/{id}/update", post(admin_sources::update))
        .route("/admin/sources/{id}/check", post(admin_sources::check))
        .route(
            "/admin/sources/{id}/drafts/{draft}/enable",
            post(admin_sources::enable_draft),
        )
        .route(
            "/admin/sources/{id}/drafts/{draft}",
            delete(admin_sources::discard_draft),
        )
        .route(
            "/admin/mcp-origins/{name}",
            put(admin_sources::put_origin).delete(admin_sources::delete_origin),
        )
        .route("/admin/mcps", get(admin_mcp::list))
        .route(
            "/admin/mcps/status",
            get(crate::routes::mcp_status::overview),
        )
        .route(
            "/admin/mcps/status/refresh",
            post(crate::routes::mcp_status::refresh),
        )
        .route("/admin/mcps/check", post(admin_mcp::check_draft))
        .route("/admin/mcps/{name}/rename", post(admin_mcp::rename))
        .route(
            "/admin/mcps/{name}",
            put(admin_crud::put_mcp).delete(admin_crud::delete_mcp),
        )
        .route("/admin/mcps/{name}/check", post(admin_mcp::check))
        .route(
            "/admin/mcps/{name}/move-secrets",
            post(admin_mcp::move_secrets),
        )
        .route("/admin/prompts", get(admin_library::prompts))
        .route(
            "/admin/prompts/{name}",
            put(admin_library::put_prompt)
                .delete(admin_library::delete_prompt)
                .layer(library_body_limit()),
        )
        .route("/admin/skills", get(admin_library::skills))
        .route(
            "/admin/skills/{name}",
            put(admin_library::put_skill)
                .delete(admin_library::delete_skill)
                .layer(library_body_limit()),
        )
        .route("/admin/library/{kind}", get(admin_library::list))
        .route(
            "/admin/library/{kind}/{name}",
            get(admin_library::get_entry),
        )
        .route(
            "/admin/library/{kind}/{name}/content",
            put(admin_library::put_content).layer(library_body_limit()),
        )
        .route(
            "/admin/library/{kind}/{name}/import",
            post(admin_library::import),
        )
        .route(
            "/admin/library/{kind}/{name}/rename",
            post(admin_library::rename),
        )
        .route(
            "/admin/library/skills/{name}/files/{*path}",
            get(admin_library::get_file)
                .put(admin_library::put_file)
                .delete(admin_library::delete_file)
                .layer(library_body_limit()),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Library の本文・ファイルを書く API の本文上限。設定で上げられる 1 ファイルの最大値に合わせる。
/// 実際の上限は設定値で検証し、これは JSON のエスケープ分も含めて受け取れるようにするためのもの。
fn library_body_limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(2 * kotoyose_domain::SkillLimits::MAX_FILE_BYTES + 64 * 1024)
}

fn admin_session() -> MethodRouter<Arc<AppState>> {
    get(sessions::admin_session_detail).delete(sessions::delete_admin_session)
}
