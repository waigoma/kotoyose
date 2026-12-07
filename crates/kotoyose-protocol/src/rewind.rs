use serde::Deserialize;

/// Host が Child にネイティブ分岐を送る前に確認する hello feature。
pub const FEATURE: &str = "rewind/1";

pub use kotoyose_domain::rewind::ForkFrom;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
/// Console が新しい会話の初回送信で指定する分岐元と境界。
pub struct Rewind {
    pub source_session: String,
    pub source_provider: Option<String>,
    pub source_runtime_session_id: Option<String>,
    pub before_interaction: i64,
}
