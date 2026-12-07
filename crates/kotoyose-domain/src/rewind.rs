use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// CLI のセッションを、保存済みのターンまで残して分岐する指示。
pub struct ForkFrom {
    pub session_id: String,
    pub at: String,
}
