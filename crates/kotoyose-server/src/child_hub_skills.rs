//! `skill-cache/1` を広告した Child への skill 転送。
//!
//! turn の前に `skill_have` で Child のキャッシュに無いダイジェストを聞き、足りない skill だけを
//! `skill_put` のチャンクで送る。チャンクは同じ種類の制御要求として 1 つずつ送り、Child の応答を待ってから
//! 次を送る (Child の受信バッファと mux の窓を超えて送り込まない)。転送の失敗は呼び出し側が従来の経路へ戻す。
use crate::child_hub::{ChildFeature, ChildHub};
use kotoyose_protocol::{
    MAX_SKILL_HAVE_DIGESTS, SKILL_CACHE_FEATURE, SkillHaveRequest, SkillHaveResult, SkillPutResult,
    SkillRef, skill_kinds, split_skill_transfer,
};
use kotoyose_runtime::skills::SkillTree;
use std::{sync::Arc, time::Duration};

/// `skill_have` の待ち時間。
const HAVE_TIMEOUT: Duration = Duration::from_secs(30);
/// チャンク 1 つの待ち時間 (Child は書き込みと、最後だけ検証・展開をする)。
const PUT_TIMEOUT: Duration = Duration::from_secs(120);

/// 転送の失敗。文面はログ用で、利用者へは返さない。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ChildSkillError(pub String);

fn fail(message: impl Into<String>) -> ChildSkillError {
    ChildSkillError(message.into())
}

impl ChildHub {
    /// Child が `skill-cache/1` を広告しているか。
    pub fn supports_skill_cache(&self, child: &str) -> bool {
        self.child_feature(child, SKILL_CACHE_FEATURE) == ChildFeature::Supported
    }

    /// `trees` が Child のキャッシュに揃うようにし、turn が参照する `skill_refs` を返す。
    pub async fn cache_skills(
        self: &Arc<Self>,
        child: &str,
        trees: &[SkillTree],
    ) -> Result<Vec<SkillRef>, ChildSkillError> {
        if !self.supports_skill_cache(child) {
            return Err(fail("child does not advertise skill caching"));
        }
        let mut digests: Vec<String> = Vec::new();
        for tree in trees {
            let digest = tree.content_hash();
            if !digests.contains(&digest) {
                digests.push(digest);
            }
        }
        if digests.len() > MAX_SKILL_HAVE_DIGESTS {
            return Err(fail("too many skills for one turn"));
        }
        for digest in self.skill_missing(child, &digests).await? {
            let tree = trees
                .iter()
                .find(|tree| tree.content_hash() == digest)
                .ok_or_else(|| fail("child asked for a skill that was not offered"))?;
            self.transfer_skill(child, &digest, tree).await?;
        }
        Ok(trees
            .iter()
            .map(|tree| SkillRef {
                name: tree.name.clone(),
                digest: tree.content_hash(),
                description: tree.description.clone(),
            })
            .collect())
    }

    /// Child のキャッシュに無いダイジェスト。要求していないダイジェストは無視する。
    async fn skill_missing(
        self: &Arc<Self>,
        child: &str,
        digests: &[String],
    ) -> Result<Vec<String>, ChildSkillError> {
        let payload = serde_json::to_value(SkillHaveRequest {
            digests: digests.to_vec(),
        })
        .map_err(|e| fail(e.to_string()))?;
        let (kind, reply) = self
            .request_control_typed(
                child,
                skill_kinds::HAVE,
                payload,
                HAVE_TIMEOUT,
                Some(skill_kinds::HAVE_CANCEL),
            )
            .await
            .map_err(|e| fail(format!("skill_have failed: {e}")))?;
        if kind != skill_kinds::HAVE_RESULT {
            return Err(fail(format!("skill_have was refused: {}", message(&reply))));
        }
        let result: SkillHaveResult = serde_json::from_value(reply)
            .map_err(|e| fail(format!("bad skill_have_result: {e}")))?;
        Ok(digests
            .iter()
            .filter(|digest| result.missing.contains(digest))
            .cloned()
            .collect())
    }

    async fn transfer_skill(
        self: &Arc<Self>,
        child: &str,
        digest: &str,
        tree: &SkillTree,
    ) -> Result<(), ChildSkillError> {
        // 同じ Child へ同じ内容を同時に送らない。待たされた側は、先の転送が終わっていれば何も送らない。
        let lock = self.skill_transfer_lock(child, digest);
        let _held = lock.lock().await;
        let result = self.transfer_locked(child, digest, tree).await;
        drop(_held);
        self.release_skill_transfer_lock(child, digest, lock);
        result
    }

    async fn transfer_locked(
        self: &Arc<Self>,
        child: &str,
        digest: &str,
        tree: &SkillTree,
    ) -> Result<(), ChildSkillError> {
        if self
            .skill_missing(child, &[digest.to_owned()])
            .await?
            .is_empty()
        {
            return Ok(());
        }
        let bytes = serde_json::to_vec(tree).map_err(|e| fail(e.to_string()))?;
        let chunks = split_skill_transfer(digest, &bytes).map_err(|e| fail(e.to_string()))?;
        tracing::info!(
            child,
            digest,
            bytes = bytes.len(),
            chunks = chunks.len(),
            "sending a skill to the child cache"
        );
        for chunk in chunks {
            let (seq, last) = (chunk.seq, chunk.last);
            let payload = serde_json::to_value(&chunk).map_err(|e| fail(e.to_string()))?;
            let (kind, reply) = self
                .request_control_typed(
                    child,
                    skill_kinds::PUT,
                    payload,
                    PUT_TIMEOUT,
                    Some(skill_kinds::PUT_CANCEL),
                )
                .await
                .map_err(|e| fail(format!("skill_put failed: {e}")))?;
            if kind != skill_kinds::PUT_RESULT {
                return Err(fail(format!("skill_put was refused: {}", message(&reply))));
            }
            let result: SkillPutResult = serde_json::from_value(reply)
                .map_err(|e| fail(format!("bad skill_put_result: {e}")))?;
            if !result.ok {
                return Err(fail(format!(
                    "child rejected the skill: {}",
                    result.error.as_deref().unwrap_or("unknown error")
                )));
            }
            if result.digest != digest || result.seq != Some(seq) || result.complete != last {
                return Err(fail("child acknowledged a different chunk"));
            }
        }
        Ok(())
    }
}

fn message(reply: &serde_json::Value) -> String {
    reply["message"]
        .as_str()
        .or_else(|| reply["error"].as_str())
        .unwrap_or("unknown error")
        .chars()
        .take(200)
        .collect()
}
