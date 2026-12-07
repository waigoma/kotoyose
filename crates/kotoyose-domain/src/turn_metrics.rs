use crate::TurnEvent;
use serde::{Deserialize, Serialize};

const CHARS_PER_TOKEN: usize = 4;
const MIN_GENERATION_MS: i32 = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnMetrics {
    pub ttft_ms: Option<i32>,
    pub gen_ms: Option<i32>,
    pub tokens: Option<i32>,
    pub estimated: Option<bool>,
    pub tokens_per_second: Option<f64>,
}

impl TurnMetrics {
    pub fn new(
        ttft_ms: Option<i32>,
        gen_ms: Option<i32>,
        tokens: Option<i32>,
        estimated: Option<bool>,
    ) -> Self {
        Self {
            ttft_ms,
            gen_ms,
            tokens,
            estimated,
            tokens_per_second: gen_ms
                .filter(|ms| *ms >= MIN_GENERATION_MS)
                .zip(tokens.filter(|tokens| *tokens > 0))
                .map(|(ms, tokens)| f64::from(tokens) * 1000.0 / f64::from(ms)),
        }
    }
}

/// 受信時点からのマイクロ秒と、シーケンス順のイベントを使って終端時の指標を求める。
pub fn compute(events: impl IntoIterator<Item = (i64, TurnEvent)>) -> TurnMetrics {
    let mut first = None;
    let mut start = None;
    let mut last = 0;
    let mut generation = 0_i64;
    let mut chars = 0_usize;
    let mut provider_tokens = None;

    for (ts, event) in events {
        let closes_window = match event {
            TurnEvent::TextDelta { text, .. } | TurnEvent::ThinkingDelta { text, .. }
                if !text.is_empty() =>
            {
                chars = chars.saturating_add(text.chars().count());
                false
            }
            TurnEvent::ToolCall { .. } => true,
            TurnEvent::Usage {
                completion_tokens, ..
            } => {
                if completion_tokens > 0 {
                    provider_tokens = Some(i32::try_from(completion_tokens).unwrap_or(i32::MAX));
                }
                continue;
            }
            _ => continue,
        };
        first.get_or_insert(ts);
        let window_start = *start.get_or_insert(ts);
        last = ts;
        if closes_window {
            generation = generation.saturating_add(ts.saturating_sub(window_start).max(0));
            start = None;
        }
    }
    if let Some(start) = start {
        generation = generation.saturating_add(last.saturating_sub(start).max(0));
    }

    let (tokens, estimated) = match provider_tokens {
        Some(tokens) => (Some(tokens), Some(false)),
        None if chars > 0 => (
            Some(i32::try_from(chars.div_ceil(CHARS_PER_TOKEN)).unwrap_or(i32::MAX)),
            Some(true),
        ),
        None => (None, None),
    };
    let millis = |us: i64| (us / 1000).clamp(0, i64::from(i32::MAX)) as i32;
    TurnMetrics::new(
        first.map(millis),
        first.map(|_| millis(generation)),
        tokens,
        estimated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(kind: &str) -> TurnEvent {
        serde_json::from_value(match kind {
            "text" => json!({"type":"text_delta","text":"あいうえお"}),
            "empty" => json!({"type":"text_delta","text":""}),
            "thinking" => json!({"type":"thinking_delta","text":"abc"}),
            "tool" => json!({"type":"tool_call","id":"t","name":"Read","kind":"read","title":"Read","status":"running"}),
            "result" => json!({"type":"tool_result","id":"t","is_error":false,"summary":""}),
            "usage" => json!({"type":"usage","prompt_tokens":10,"completion_tokens":12,"cache_read_tokens":0,"cache_write_tokens":0}),
            "zero" => json!({"type":"usage","prompt_tokens":10,"completion_tokens":0,"cache_read_tokens":0,"cache_write_tokens":0}),
            code => json!({"type":"error","code":code,"message":"ended","retryable":false}),
        }).unwrap()
    }

    #[test]
    fn computes_windows_for_output_in_sequence_order() {
        type Case = (
            &'static str,
            &'static [(i64, &'static str)],
            Option<i32>,
            i32,
            Option<i32>,
        );
        let cases: &[Case] = &[
            (
                "text",
                &[(100, "text"), (600, "text")],
                Some(100),
                500,
                Some(3),
            ),
            (
                "tool gap",
                &[
                    (100, "text"),
                    (200, "tool"),
                    (2000, "result"),
                    (3000, "text"),
                    (3400, "text"),
                ],
                Some(100),
                500,
                Some(4),
            ),
            (
                "parallel calls",
                &[(100, "text"), (600, "tool"), (900, "tool")],
                Some(100),
                500,
                Some(2),
            ),
            (
                "thinking only",
                &[(100, "thinking"), (599, "thinking")],
                Some(100),
                499,
                Some(2),
            ),
            (
                "tool first",
                &[(100, "tool"), (900, "text")],
                Some(100),
                0,
                Some(2),
            ),
            ("empty", &[(100, "empty"), (600, "result")], None, 0, None),
            (
                "failure",
                &[(100, "text"), (600, "thinking"), (2000, "failed")],
                Some(100),
                500,
                Some(2),
            ),
            (
                "cancel",
                &[(100, "thinking"), (600, "text"), (3000, "cancelled")],
                Some(100),
                500,
                Some(2),
            ),
        ];
        for (name, events, ttft, generation_ms, tokens) in cases {
            let metrics = compute(events.iter().map(|&(ms, kind)| (ms * 1000, event(kind))));
            assert_eq!(
                (
                    metrics.ttft_ms,
                    metrics.gen_ms,
                    metrics.tokens,
                    metrics.estimated
                ),
                (
                    *ttft,
                    ttft.map(|_| *generation_ms),
                    *tokens,
                    tokens.map(|_| true)
                ),
                "{name}"
            );
            assert_eq!(
                metrics.tokens_per_second,
                tokens
                    .filter(|_| *generation_ms >= 500)
                    .map(|tokens| f64::from(tokens) * 1000.0 / f64::from(*generation_ms)),
                "{name}"
            );
        }
    }

    #[test]
    fn last_positive_provider_usage_overrides_estimates() {
        let events = [
            (0, event("text")),
            (500_000, event("text")),
            (600_000, event("zero")),
            (700_000, event("usage")),
        ];
        let metrics = compute(events.clone());
        assert_eq!(metrics.tokens, Some(12));
        assert_eq!(metrics.tokens_per_second, Some(24.0));
        let metrics = compute(events.into_iter().take(3));
        assert_eq!(metrics.tokens, Some(3));
        assert_eq!(metrics.estimated, Some(true));
        assert_eq!(metrics.tokens_per_second, Some(6.0));
        let metrics = compute([(0, event("usage")), (1, event("zero"))]);
        assert_eq!(metrics.tokens, Some(12));
        assert_eq!(metrics.gen_ms, None);
    }

    #[test]
    fn estimates_round_up_at_character_boundaries() {
        for (chars, tokens) in [(7, 2), (8, 2), (9, 3)] {
            let metrics = compute([(
                0,
                TurnEvent::TextDelta {
                    text: "字".repeat(chars),
                    block: None,
                },
            )]);
            assert_eq!(metrics.tokens, Some(tokens));
        }
    }
}
