pub(crate) mod admin_api;
pub(crate) mod admin_host_update;
pub(crate) mod admin_provider_auth;
mod handoff;
pub(crate) mod health;
mod rewind;
pub(crate) mod session_settings;
pub(crate) mod sessions;

pub(crate) mod admin_components;
pub(crate) mod admin_crud;
pub(crate) mod admin_library;
pub(crate) mod admin_mcp;
pub(crate) mod admin_skill_limits;
pub(crate) mod admin_sources;
pub(crate) mod chat;
pub(crate) mod children;
pub(crate) mod folders;
pub(crate) mod projects;
pub(crate) mod sessions_continue;
pub(crate) mod tags;

mod transcript;

pub(crate) mod declaration_bump;

pub(crate) mod admin_providers;
pub(crate) mod probe_cache;

pub(crate) mod admin_login;

pub(crate) mod chat_candidates;
pub(crate) mod chat_combo;
mod chat_context;
mod chat_delegation;
mod chat_execution;
mod chat_guard;
mod chat_headers;
mod chat_prepare;
pub(crate) use chat_prepare::expand_home;
mod chat_response;
mod chat_selection;
mod chat_settings;
mod chat_start;
pub(crate) use chat_start::expand_host_auth_paths;
pub(crate) mod chat_agents;
pub(crate) mod chat_turn;
mod chat_window;
pub(crate) mod mcp_server;
pub(crate) mod mcp_status;
pub(crate) mod turns;
