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
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// キャッシュ全体の上限。超えたら利用時刻の古い項目から消す。
pub(crate) const CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// 同時に受け付ける転送の数。一時ファイルで使えるディスクを抑える。
const MAX_TRANSFERS: usize = 4;
/// この時間チャンクが来ない転送は、Host が諦めたものとして新しい転送の邪魔をさせない。
const STALE_AFTER: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct Transfers {
    active: Mutex<HashMap<String, Progress>>,
    generation: AtomicU64,
}

struct Progress {
    /// この転送の持ち主を表す番号。自分の状態と一時ファイルだけを消すために使う。
    generation: u64,
    next: u32,
    bytes: usize,
    touched: Instant,
}

impl Transfers {
    /// 転送 `generation` の状態と一時ファイルを消す。同じダイジェストの新しい転送には触れない。
    fn remove(&self, root: &Path, digest: &str, generation: u64) {
        let mut active = self.active.lock().expect("transfers");
        if active
            .get(digest)
            .is_some_and(|p| p.generation == generation)
        {
            active.remove(digest);
        }
        drop(active);
        let _ = std::fs::remove_file(part_path(root, digest, generation));
    }
}

/// `put` が途中で捨てられた (Host の取り消し) ときに、動いているチャンクの転送を片付けるための共有状態。
#[derive(Default)]
struct CancelState {
    cancelled: bool,
    finished: bool,
    owned: Option<(String, u64)>,
}

struct CancelGuard {
    state: Arc<Mutex<CancelState>>,
    root: PathBuf,
    transfers: Arc<Transfers>,
    armed: bool,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut state = self.state.lock().expect("cancel state");
        state.cancelled = true;
        // チャンクがもう終わっているなら今ここで片付ける。走っているなら、そのチャンクが終わるときに片付ける。
        if state.finished
            && let Some((digest, generation)) = state.owned.take()
        {
            self.transfers.remove(&self.root, &digest, generation);
        }
    }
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
    let state = Arc::new(Mutex::new(CancelState::default()));
    let mut guard = CancelGuard {
        state: state.clone(),
        root: root.clone(),
        transfers: transfers.clone(),
        armed: true,
    };
    let outcome = tokio::task::spawn_blocking(move || {
        let (outcome, owned) = put_chunk_owned(&root, &transfers, &request, Instant::now());
        finish_chunk(&state, &root, &transfers, owned);
        outcome
    })
    .await
    .context("skill transfer task failed")?;
    guard.armed = false;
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

/// チャンクの処理が終わったことを記録する。処理中に取り消されていたなら、その転送をここで片付ける。
fn finish_chunk(
    state: &Mutex<CancelState>,
    root: &Path,
    transfers: &Transfers,
    owned: Option<(String, u64)>,
) {
    let mut state = state.lock().expect("cancel state");
    state.finished = true;
    if state.cancelled {
        if let Some((digest, generation)) = owned {
            transfers.remove(root, &digest, generation);
        }
    } else {
        state.owned = owned;
    }
}

fn part_path(root: &Path, digest: &str, generation: u64) -> PathBuf {
    root.join(INCOMING_DIR)
        .join(format!("{digest}.{generation}.part"))
}

/// 1 チャンクを受け取る。最後のチャンクで全体を検証して保存し、true を返す。失敗した転送の一時ファイルは消す。
#[cfg(test)]
pub(super) fn put_chunk(
    root: &Path,
    transfers: &Transfers,
    request: &SkillPutRequest,
) -> Result<bool> {
    put_chunk_owned(root, transfers, request, Instant::now()).0
}

/// `put_chunk` と、このチャンクが属する転送 (ダイジェストと番号)。転送の持ち主が決まる前に失敗したら None。
/// 失敗か最後のチャンクなら、持ち主の状態はここで片付けて None を返す。
fn put_chunk_owned(
    root: &Path,
    transfers: &Transfers,
    request: &SkillPutRequest,
    now: Instant,
) -> (Result<bool>, Option<(String, u64)>) {
    let mut owner = None;
    let result = append(root, transfers, request, now, &mut owner);
    match owner {
        Some(generation) if result.is_err() || request.last => {
            transfers.remove(root, &request.digest, generation);
            (result, None)
        }
        Some(generation) => (result, Some((request.digest.clone(), generation))),
        None => (result, None),
    }
}

fn append(
    root: &Path,
    transfers: &Transfers,
    request: &SkillPutRequest,
    now: Instant,
    owner: &mut Option<u64>,
) -> Result<bool> {
    ensure!(valid_skill_digest(&request.digest), "invalid skill digest");
    let bytes = request.decode()?;
    ensure_plain_dir(root)?;
    let incoming = root.join(INCOMING_DIR);
    ensure_plain_dir(&incoming)?;
    let part = {
        let mut active = transfers.active.lock().expect("transfers");
        if request.seq == 0 {
            // Host が諦めたまま残った転送を先に片付けてから、空きがあるか数える。
            let stale: Vec<(String, u64)> = active
                .iter()
                .filter(|(_, p)| now.saturating_duration_since(p.touched) > STALE_AFTER)
                .map(|(digest, p)| (digest.clone(), p.generation))
                .collect();
            for (digest, generation) in stale {
                active.remove(&digest);
                let _ = std::fs::remove_file(part_path(root, &digest, generation));
            }
            ensure!(
                active.contains_key(&request.digest) || active.len() < MAX_TRANSFERS,
                "too many skill transfers in progress"
            );
            let generation = transfers.generation.fetch_add(1, Ordering::Relaxed) + 1;
            // 切れた接続が同じ番号で残した一時ファイルがあれば消す。
            let _ = std::fs::remove_file(part_path(root, &request.digest, generation));
            // 同じダイジェストをやり直すときは、前の転送の一時ファイルを置き換える。
            if let Some(previous) = active.insert(
                request.digest.clone(),
                Progress {
                    generation,
                    next: 0,
                    bytes: 0,
                    touched: now,
                },
            ) {
                let _ = std::fs::remove_file(part_path(root, &request.digest, previous.generation));
            }
        }
        // 持ち主を確かめる前の失敗 (順序の違い、開始なし) は、状態を変えない。別の転送の状態かもしれない。
        let progress = active
            .get_mut(&request.digest)
            .context("skill transfer was not started")?;
        if request.seq == 0 {
            *owner = Some(progress.generation);
        }
        ensure!(progress.next == request.seq, "skill chunk is out of order");
        *owner = Some(progress.generation);
        ensure!(
            progress.bytes + bytes.len() <= MAX_SKILL_TRANSFER_BYTES,
            "skill transfer is too large"
        );
        progress.touched = now;
        progress.next += 1;
        progress.bytes += bytes.len();
        part_path(root, &request.digest, progress.generation)
    };
    let mut file = std::fs::OpenOptions::new()
        .create(request.seq == 0)
        .create_new(request.seq == 0)
        .append(true)
        .open(&part)
        .context("cannot write the skill transfer")?;
    file.write_all(&bytes)?;
    file.flush()?;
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

    fn part_files(root: &Path) -> usize {
        std::fs::read_dir(root.join(INCOMING_DIR))
            .map(|d| d.count())
            .unwrap_or(0)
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
        // 順序の違うチャンクは断る。別の転送の状態かもしれないので、進行中の転送は壊さない。
        put_chunk(&root, &transfers, &parts[0]).unwrap();
        assert!(put_chunk(&root, &transfers, &parts[2]).is_err());
        // 最初からやり直せば、前の一時ファイルは置き換わる。
        put_chunk(&root, &transfers, &parts[0]).unwrap();
        assert_eq!(part_files(&root), 1);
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

    #[test]
    fn abandoned_transfers_are_evicted_once_idle_so_new_ones_can_start() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let transfers = Transfers::default();
        let blob = vec![1u8; 700_000];
        let start = Instant::now();
        for i in 0..MAX_TRANSFERS {
            let tree = demo(&[("a.bin", &blob), (&format!("n{i}"), b"x")]);
            put_chunk_owned(&root, &transfers, &chunks(&tree)[0], start)
                .0
                .unwrap();
        }
        let extra = demo(&[("a.bin", &blob), ("zz", b"x")]);
        let first = chunks(&extra);
        // まだ新しい転送が 4 件あるうちは断る。
        let soon = start + STALE_AFTER;
        assert!(
            put_chunk_owned(&root, &transfers, &first[0], soon)
                .0
                .is_err()
        );
        // 120 秒を超えて止まっているなら、片付けて受け付ける。
        let later = start + STALE_AFTER + Duration::from_secs(1);
        assert!(
            put_chunk_owned(&root, &transfers, &first[0], later)
                .0
                .is_ok()
        );
        assert_eq!(part_files(&root), 1);
        assert_eq!(transfers.active.lock().unwrap().len(), 1);
        for part in &first[1..] {
            assert!(put_chunk_owned(&root, &transfers, part, later).0.is_ok());
        }
        assert!(skills::is_cached(&root, &extra.content_hash()));
    }

    #[test]
    fn a_late_cleanup_of_an_abandoned_transfer_leaves_the_newer_one_alone() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let transfers = Transfers::default();
        let tree = demo(&[("a.bin", &vec![3u8; 1_200_000])]);
        let parts = chunks(&tree);
        let now = Instant::now();
        let (_, old) = put_chunk_owned(&root, &transfers, &parts[0], now);
        let (digest, old_generation) = old.unwrap();
        // 同じ内容を最初から送り直した新しい転送。
        let (_, new) = put_chunk_owned(&root, &transfers, &parts[0], now);
        assert_ne!(new.unwrap().1, old_generation);
        // 古い転送の後始末が遅れて届いても、新しい転送の状態と一時ファイルは消えない。
        transfers.remove(&root, &digest, old_generation);
        assert_eq!(part_files(&root), 1);
        for part in &parts[1..] {
            put_chunk(&root, &transfers, part).unwrap();
        }
        assert!(skills::is_cached(&root, &digest));
        assert!(no_part_left(&root));
    }

    #[test]
    fn cancelling_a_chunk_drops_its_transfer_whether_it_finished_first_or_not() {
        let cache = Cache(tempfile::tempdir().unwrap());
        let root = cache.root();
        let transfers = Arc::new(Transfers::default());
        let tree = demo(&[("a.bin", &vec![4u8; 1_200_000])]);
        let parts = chunks(&tree);
        // チャンクが終わった後の取り消し: guard が片付ける。
        let (_, owned) = put_chunk_owned(&root, &transfers, &parts[0], Instant::now());
        let state = Arc::new(Mutex::new(CancelState {
            finished: true,
            owned,
            ..Default::default()
        }));
        drop(CancelGuard {
            state,
            root: root.clone(),
            transfers: transfers.clone(),
            armed: true,
        });
        assert!(transfers.active.lock().unwrap().is_empty());
        assert!(no_part_left(&root));
        // 取り消しが先に来た場合は、チャンクの完了側が片付ける。
        let state = Arc::new(Mutex::new(CancelState::default()));
        drop(CancelGuard {
            state: state.clone(),
            root: root.clone(),
            transfers: transfers.clone(),
            armed: true,
        });
        let (_, owned) = put_chunk_owned(&root, &transfers, &parts[0], Instant::now());
        assert_eq!(part_files(&root), 1);
        finish_chunk(&state, &root, &transfers, owned);
        assert!(transfers.active.lock().unwrap().is_empty());
        assert!(no_part_left(&root));
        // 取り消しされなかった (armed=false) 転送は残る。
        let (_, owned) = put_chunk_owned(&root, &transfers, &parts[0], Instant::now());
        assert!(owned.is_some());
        drop(CancelGuard {
            state: Arc::default(),
            root: root.clone(),
            transfers: transfers.clone(),
            armed: false,
        });
        assert_eq!(part_files(&root), 1);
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
