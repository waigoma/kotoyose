//! Host から `skill_put` で受け取った skill をダイジェスト単位でキャッシュする。
//!
//! チャンクは `<cache>/.incoming/<digest>.part` に追記し、最後のチャンクで全体を読み直して
//! 構造とダイジェストを検証してから、通常の展開 (一時ディレクトリ + rename) でキャッシュへ置く。
//! 検証前の内容は完成したキャッシュ項目の場所に現れず、途中で切断されても半端な項目は残らない
//! (残るのは `.incoming` の一時ファイルで、次の転送か GC が消す)。
//! 上限は Host の設定と無関係に固定する: 1 ファイル 64 MiB、1 skill 256 MiB、キャッシュ全体 1 GiB。
use super::{emit, instructions::skill_cache_dir};
use crate::frame::Frame;
use crate::runner::Event;
use anyhow::{Context, Result, ensure};
use kotoyose_domain::SkillLimits;
use kotoyose_protocol::{
    MAX_SKILL_HAVE_DIGESTS, MAX_SKILL_TRANSFER_BYTES, SkillHaveRequest, SkillHaveResult,
    SkillPutRequest, SkillPutResult, skill_kinds, valid_skill_digest,
};
use kotoyose_runtime::skills::{self, INCOMING_DIR, SkillTree};
use serde_json::json;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

/// キャッシュ全体の上限。超えたら利用時刻の古い項目から消す。
pub(crate) const CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// 同時に受け付ける転送の数。一時ファイルで使えるディスクを抑える。
const MAX_TRANSFERS: usize = 4;

#[derive(Default)]
pub(super) struct Transfers(Mutex<HashMap<String, Progress>>);

struct Progress {
    next: u32,
    bytes: usize,
}

pub(super) async fn have(
    sender: &mpsc::Sender<Event>,
    id: u32,
    home: &Path,
    payload: &serde_json::Value,
) -> Result<()> {
    let request: SkillHaveRequest =
        serde_json::from_value(payload.clone()).context("invalid skill_have")?;
    ensure!(
        request.digests.len() <= MAX_SKILL_HAVE_DIGESTS
            && request.digests.iter().all(|d| valid_skill_digest(d)),
        "invalid skill digests"
    );
    let root = skill_cache_dir(home);
    skills::gc_if_due(&root);
    let missing = request
        .digests
        .into_iter()
        .filter(|digest| !skills::is_cached(&root, digest))
        .collect();
    emit(
        sender,
        Frame::new(
            id,
            skill_kinds::HAVE_RESULT,
            serde_json::to_value(SkillHaveResult { missing })?,
        ),
    )
    .await
}

pub(super) async fn put(
    sender: &mpsc::Sender<Event>,
    id: u32,
    home: &Path,
    transfers: Arc<Transfers>,
    payload: &serde_json::Value,
) -> Result<()> {
    let request: SkillPutRequest =
        serde_json::from_value(payload.clone()).context("invalid skill_put")?;
    let root = skill_cache_dir(home);
    let digest = request.digest.clone();
    let seq = request.seq;
    let outcome = tokio::task::spawn_blocking(move || put_chunk(&root, &transfers, &request))
        .await
        .context("skill transfer task failed")?;
    let result = match outcome {
        Ok(complete) => SkillPutResult {
            digest,
            ok: true,
            seq: Some(seq),
            complete,
            error: None,
        },
        Err(error) => SkillPutResult {
            digest,
            ok: false,
            seq: Some(seq),
            complete: false,
            error: Some(kotoyose_storage::importer::redact(&format!("{error:#}"))),
        },
    };
    emit(
        sender,
        Frame::new(id, skill_kinds::PUT_RESULT, json!(result)),
    )
    .await
}

fn part_path(root: &Path, digest: &str) -> PathBuf {
    root.join(INCOMING_DIR).join(format!("{digest}.part"))
}

/// 1 チャンクを受け取る。最後のチャンクで全体を検証して保存し、true を返す。失敗した転送の一時ファイルは消す。
pub(super) fn put_chunk(
    root: &Path,
    transfers: &Transfers,
    request: &SkillPutRequest,
) -> Result<bool> {
    let result = append(root, transfers, request);
    if (result.is_err() || request.last) && valid_skill_digest(&request.digest) {
        transfers
            .0
            .lock()
            .expect("transfers")
            .remove(&request.digest);
        let _ = std::fs::remove_file(part_path(root, &request.digest));
    }
    result
}

fn append(root: &Path, transfers: &Transfers, request: &SkillPutRequest) -> Result<bool> {
    let bytes = request.decode()?;
    ensure_plain_dir(root)?;
    let incoming = root.join(INCOMING_DIR);
    ensure_plain_dir(&incoming)?;
    let part = part_path(root, &request.digest);
    {
        let mut transfers = transfers.0.lock().expect("transfers");
        if request.seq == 0 {
            ensure!(
                transfers.contains_key(&request.digest) || transfers.len() < MAX_TRANSFERS,
                "too many skill transfers in progress"
            );
            transfers.insert(request.digest.clone(), Progress { next: 0, bytes: 0 });
            let _ = std::fs::remove_file(&part);
        }
        let progress = transfers
            .get_mut(&request.digest)
            .context("skill transfer was not started")?;
        ensure!(progress.next == request.seq, "skill chunk is out of order");
        ensure!(
            progress.bytes + bytes.len() <= MAX_SKILL_TRANSFER_BYTES,
            "skill transfer is too large"
        );
        let mut file = std::fs::OpenOptions::new()
            .create(request.seq == 0)
            .create_new(request.seq == 0)
            .append(true)
            .open(&part)
            .context("cannot write the skill transfer")?;
        file.write_all(&bytes)?;
        file.flush()?;
        progress.next += 1;
        progress.bytes += bytes.len();
    }
    if !request.last {
        return Ok(false);
    }
    finalize(root, &request.digest, &part)?;
    Ok(true)
}

fn ensure_plain_dir(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => ensure!(
            m.is_dir() && !m.file_type().is_symlink(),
            "skill cache path is not a directory"
        ),
        Err(_) => std::fs::create_dir_all(path)?,
    }
    Ok(())
}

/// 受け取ったツリーを検証し、ダイジェストが一致したときだけキャッシュへ展開する。
fn finalize(root: &Path, digest: &str, part: &Path) -> Result<()> {
    let file = std::fs::File::open(part)?;
    let tree: SkillTree = serde_json::from_reader(std::io::BufReader::new(file))
        .context("skill transfer is not a skill tree")?;
    tree.validate(&SkillLimits::CEILING)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        tree.content_hash() == digest,
        "skill digest does not match its content"
    );
    skills::materialize(root, &tree).map_err(|e| anyhow::anyhow!("{e}"))?;
    skills::enforce_cache_cap(root, CACHE_MAX_BYTES, &[digest]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_domain::SkillContent;
    use kotoyose_protocol::split_skill_transfer;

    struct Cache(tempfile::TempDir);
    impl Cache {
        fn root(&self) -> PathBuf {
            self.0.path().join("skill-cache")
        }
    }
    impl Drop for Cache {
        fn drop(&mut self) {
            let _ = skills::remove_cache(&self.root());
        }
    }

    fn demo(extra: &[(&str, &[u8])]) -> SkillTree {
        let mut files = std::collections::BTreeMap::new();
        files.insert(
            "SKILL.md".to_owned(),
            SkillContent::from("---\ndescription: d\n---\nbody"),
        );
        for (path, bytes) in extra {
            files.insert((*path).to_owned(), SkillContent::from_bytes(bytes.to_vec()));
        }
        SkillTree {
            name: "demo".into(),
            description: None,
            files,
        }
    }

    fn chunks(tree: &SkillTree) -> Vec<SkillPutRequest> {
        split_skill_transfer(&tree.content_hash(), &serde_json::to_vec(tree).unwrap()).unwrap()
    }

    fn no_part_left(root: &Path) -> bool {
        std::fs::read_dir(root.join(INCOMING_DIR))
            .map(|mut d| d.next().is_none())
            .unwrap_or(true)
    }

    #[test]
    fn a_multi_chunk_transfer_is_reassembled_verified_and_cached_with_binary_files() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        // 2 チャンクにまたがる大きさのバイナリを含める。
        let blob: Vec<u8> = (0..700_000u32).map(|i| (i % 253) as u8).collect();
        let tree = demo(&[("assets/logo.png", &blob), ("references/a.md", b"a")]);
        let parts = chunks(&tree);
        assert!(parts.len() >= 2);
        let transfers = Transfers::default();
        for (i, part) in parts.iter().enumerate() {
            let done = put_chunk(&root, &transfers, part).unwrap();
            assert_eq!(done, i + 1 == parts.len());
            if !done {
                assert!(!root.join(tree.content_hash()).exists());
            }
        }
        assert!(skills::is_cached(&root, &tree.content_hash()));
        let bytes =
            std::fs::read(root.join(tree.content_hash()).join("demo/assets/logo.png")).unwrap();
        assert_eq!(bytes, blob);
        assert!(no_part_left(&root));
        let loaded = skills::load_cached(&root, &tree.content_hash(), "demo", None).unwrap();
        assert_eq!(loaded.files, tree.files);
    }

    #[test]
    fn a_digest_mismatch_is_rejected_and_nothing_is_cached() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let tree = demo(&[]);
        let other = demo(&[("x", b"y")]);
        let parts =
            split_skill_transfer(&other.content_hash(), &serde_json::to_vec(&tree).unwrap())
                .unwrap();
        let error = put_chunk(&root, &Transfers::default(), &parts[0]).unwrap_err();
        assert!(error.to_string().contains("digest"), "{error}");
        assert!(!skills::is_cached(&root, &other.content_hash()));
        assert!(!root.join(other.content_hash()).exists());
        assert!(no_part_left(&root));
    }

    #[test]
    fn malformed_and_unsafe_trees_are_rejected() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let send = |json: &[u8], digest: &str| {
            let parts = split_skill_transfer(digest, json).unwrap();
            put_chunk(&root, &Transfers::default(), &parts[0]).unwrap_err()
        };
        let digest = "0123456789abcdef0123456789abcdef";
        // JSON ではない、パス脱出、絶対パス、SKILL.md なし。
        send(b"not json", digest);
        for files in [
            r#"{"SKILL.md":"x","../escape":"y"}"#,
            r#"{"SKILL.md":"x","/abs":"y"}"#,
            r#"{"SKILL.md":"x","a\\b":"y"}"#,
            r#"{"README.md":"x"}"#,
        ] {
            let json = format!(r#"{{"name":"demo","files":{files}}}"#);
            send(json.as_bytes(), digest);
        }
        // 深さと長さ。
        let deep = ["a"; 9].join("/");
        send(
            format!(r#"{{"name":"demo","files":{{"SKILL.md":"x","{deep}":"y"}}}}"#).as_bytes(),
            digest,
        );
        let long = "a".repeat(513);
        send(
            format!(r#"{{"name":"demo","files":{{"SKILL.md":"x","{long}":"y"}}}}"#).as_bytes(),
            digest,
        );
        assert!(!root.join(digest).exists());
        assert!(no_part_left(&root));
    }

    #[test]
    fn oversized_files_are_rejected_by_the_child_cap() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let huge = vec![b'a'; SkillLimits::CEILING.file_bytes + 1];
        let tree = demo(&[("big.txt", &huge)]);
        let transfers = Transfers::default();
        let mut last = None;
        for part in chunks(&tree) {
            last = Some(put_chunk(&root, &transfers, &part));
        }
        assert!(last.unwrap().is_err());
        assert!(!skills::is_cached(&root, &tree.content_hash()));
        assert!(no_part_left(&root));
    }

    #[test]
    fn out_of_order_missing_start_and_bad_chunks_abort_the_transfer() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let blob = vec![7u8; 1_200_000];
        let tree = demo(&[("a.bin", &blob)]);
        let parts = chunks(&tree);
        assert!(parts.len() >= 3);
        let transfers = Transfers::default();
        // 先頭を飛ばした転送。
        assert!(put_chunk(&root, &transfers, &parts[1]).is_err());
        // 順序の入れ替えは転送ごと破棄する。
        put_chunk(&root, &transfers, &parts[0]).unwrap();
        assert!(put_chunk(&root, &transfers, &parts[2]).is_err());
        assert!(put_chunk(&root, &transfers, &parts[1]).is_err());
        assert!(no_part_left(&root));
        // 壊れた base64 と不正なダイジェスト。
        let mut bad = parts[0].clone();
        bad.data = "***".into();
        assert!(put_chunk(&root, &transfers, &bad).is_err());
        bad = parts[0].clone();
        bad.digest = "../../etc".into();
        assert!(put_chunk(&root, &transfers, &bad).is_err());
        assert!(!root.join("../../etc").exists());
        // 失敗の後は最初からやり直せる。
        for part in &parts {
            put_chunk(&root, &transfers, part).unwrap();
        }
        assert!(skills::is_cached(&root, &tree.content_hash()));
    }

    #[test]
    fn a_transfer_cut_off_midway_leaves_no_cache_entry_and_restarts_cleanly() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let tree = demo(&[("a.bin", &vec![9u8; 1_200_000])]);
        let parts = chunks(&tree);
        // 接続が切れて runner ごと捨てられた状態を、新しい Transfers で再現する。
        put_chunk(&root, &Transfers::default(), &parts[0]).unwrap();
        assert!(!root.join(tree.content_hash()).exists());
        assert!(!skills::is_cached(&root, &tree.content_hash()));
        let fresh = Transfers::default();
        for part in &parts {
            put_chunk(&root, &fresh, part).unwrap();
        }
        assert!(skills::is_cached(&root, &tree.content_hash()));
        assert!(no_part_left(&root));
    }

    #[test]
    fn concurrent_transfers_are_bounded() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let transfers = Transfers::default();
        let blob = vec![1u8; 700_000];
        for i in 0..MAX_TRANSFERS {
            let tree = demo(&[("a.bin", &blob), (&format!("n{i}"), b"x")]);
            put_chunk(&root, &transfers, &chunks(&tree)[0]).unwrap();
        }
        let extra = demo(&[("a.bin", &blob), ("zz", b"x")]);
        assert!(put_chunk(&root, &transfers, &chunks(&extra)[0]).is_err());
    }

    #[tokio::test]
    async fn have_reports_only_the_missing_digests_and_rejects_bad_ones() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let home = cache.0.path();
        let tree = demo(&[]);
        let digest = tree.content_hash();
        let absent = "f".repeat(32);
        let (tx, mut rx) = mpsc::channel(4);
        have(&tx, 5, home, &json!({"digests":[digest, absent]}))
            .await
            .unwrap();
        let Event::Read(Ok(Some(frame))) = rx.recv().await.unwrap() else {
            panic!()
        };
        assert_eq!(frame.payload().unwrap()["missing"], json!([digest, absent]));
        skills::materialize(&skill_cache_dir(home), &tree).unwrap();
        have(&tx, 5, home, &json!({"digests":[digest, absent]}))
            .await
            .unwrap();
        let Event::Read(Ok(Some(frame))) = rx.recv().await.unwrap() else {
            panic!()
        };
        assert_eq!(frame.envelope.kind, "skill_have_result");
        assert_eq!(frame.payload().unwrap()["missing"], json!([absent]));
        assert!(
            have(&tx, 5, home, &json!({"digests":["nope"]}))
                .await
                .is_err()
        );
        let many: Vec<_> = (0..65).map(|_| absent.clone()).collect();
        assert!(have(&tx, 5, home, &json!({"digests":many})).await.is_err());
    }
}
