//! Child から中継された承認要求を、turn の承認方式に従って Host が判定する。
use kotoyose_domain::TurnEvent;
use kotoyose_domain::{
    ApprovalDecision,
    approval::{Rule, ToolClass, TurnApproval},
};
use kotoyose_runtime::{TurnApprovals, approvals::PendingApproval};

/// 要求に対する Host の次の動作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelayStep {
    /// ユーザーへ出さず、この判断を Child へ返す。
    Answer(ApprovalDecision),
    /// ユーザーへ出して回答を待つ。分類は旧 alias では None。
    Surface(Option<ToolClass>),
}

/// ツール種別に対する動作を決める。旧 alias は分類へ変換せず、常にユーザーへ出す。
pub(crate) fn plan(
    approval: TurnApproval,
    approvals: Option<&TurnApprovals>,
    tool_kind: &str,
) -> RelayStep {
    let TurnApproval::Policy(policy) = approval else {
        return RelayStep::Surface(None);
    };
    let class = ToolClass::of_kind(tool_kind);
    match policy.rule(class) {
        Rule::Allow => RelayStep::Answer(ApprovalDecision::AllowOnce),
        Rule::Deny => RelayStep::Answer(ApprovalDecision::RejectOnce),
        Rule::Ask if approvals.is_some_and(|a| a.granted(class)) => {
            RelayStep::Answer(ApprovalDecision::AllowOnce)
        }
        Rule::Ask => RelayStep::Surface(Some(class)),
    }
}

/// ユーザーの回答を Child へ返す判断に変える。Child は `allow_for_session` を受け取らない。
/// セッション許可は Host 側の分類単位の許可として記録し、Child には 1 回限りの許可として返す。
pub(crate) fn child_decision(
    class: Option<ToolClass>,
    approvals: Option<&TurnApprovals>,
    decision: ApprovalDecision,
) -> ApprovalDecision {
    match decision {
        ApprovalDecision::AllowForSession => {
            if let (Some(class), Some(approvals)) = (class, approvals) {
                approvals.grant(class);
            }
            ApprovalDecision::AllowOnce
        }
        other => other,
    }
}

/// 要求を承認 registry へ登録し、配信するイベントと回答の待機ハンドルを返す。
/// 承認チャネルが無い、または登録できないときは None で、呼び出し側は拒否として扱う。
pub(crate) fn surface(
    approvals: Option<&TurnApprovals>,
    tool_call_id: &str,
    title: &str,
    tool_kind: &str,
) -> Option<(TurnEvent, PendingApproval)> {
    approvals?.request(tool_call_id, title, tool_kind).ok()
}
