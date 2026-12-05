//! OpenAI 互換ワイヤ、Host と Child のフレーム、`kotoyose.provider-data/1`。
//! 実行や永続化は持たず、配送形式と宣言の検証だけを担当する。

mod child_frame;
pub mod delegation_relay;
pub mod handoff;
mod openai;
mod provider_data;
pub mod rewind;

pub use child_frame::*;
pub use openai::*;
pub use provider_data::*;
