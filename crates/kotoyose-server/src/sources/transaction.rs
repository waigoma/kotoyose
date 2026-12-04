//! Library 文書・由来レコード・config を 1 つの変更として適用し、失敗時に巻き戻す。
//!
//! 書き込み順は Library → 由来レコード → config。config の書き込みはここの
//! `commit_config` だけが行う。レコード保存後から config 反映までの間にプロセスが
//! 落ちると、config に無いスキルを指すレコードが残る。読み出し側は config との
//! 突き合わせを前提にせず (load_all / owner / forget / update はそのまま動く)、
//! 更新は選び直したスキルを config へ戻す。手元の編集を残す (Keep) スキルも、
//! config に無ければ定義だけを戻す (Library の文書は書かない)。

use kotoyose_domain::{ConfigV2, SkillContent, SkillLimits};
use kotoyose_sources::model::SourceRecord;
use kotoyose_storage::library::LibraryKind;

use super::{commit_config, save};
use crate::{error::AppError, state::AppState};

pub(super) type Files = Vec<(String, SkillContent)>;

/// 1 スキルの Library 書き込みと、巻き戻し用の書き込み前の内容。
pub(super) struct LibraryWrite {
    pub name: String,
    pub files: Files,
    pub previous: Files,
}

pub(super) struct Change {
    pub writes: Vec<LibraryWrite>,
    pub record: SourceRecord,
    /// 既存レコードを置き換える場合の元の内容。新規なら None (失敗時に削除する)。
    pub previous_record: Option<SourceRecord>,
    pub next: ConfigV2,
}

pub(super) async fn library_files(state: &AppState, name: &str) -> Result<Files, AppError> {
    Ok(state
        .library
        .get_all(LibraryKind::Skills, name)
        .await?
        .into_iter()
        .map(|doc| (doc.path, doc.content))
        .collect())
}

/// config 書き込みロックを保持した状態で呼ぶ。失敗時は書き込み済みの分を元へ戻す。
pub(super) async fn commit(
    state: &AppState,
    config: &mut ConfigV2,
    change: Change,
) -> Result<(), AppError> {
    let limits = config.skill_limits();
    let mut attempted = 0;
    let mut record_attempted = false;
    let result = async {
        for write in &change.writes {
            attempted += 1;
            state
                .library
                .replace_all_with(LibraryKind::Skills, &write.name, &write.files, &limits)
                .await?;
        }
        record_attempted = true;
        save(state, &change.record).await?;
        commit_config(state, config, change.next.clone()).await
    }
    .await;
    let Err(error) = result else {
        return Ok(());
    };
    for write in change.writes.iter().take(attempted).rev() {
        if state
            .library
            .replace_all_with(
                LibraryKind::Skills,
                &write.name,
                &write.previous,
                &SkillLimits::CEILING,
            )
            .await
            .is_err()
        {
            tracing::warn!("failed to restore library documents after a source change");
        }
    }
    if record_attempted {
        let restored = match &change.previous_record {
            Some(previous) => save(state, previous).await.is_ok(),
            None => state.source_store.delete(&change.record.id).await.is_ok(),
        };
        if !restored {
            tracing::warn!("failed to restore the source record after a source change");
        }
    }
    Err(error)
}
