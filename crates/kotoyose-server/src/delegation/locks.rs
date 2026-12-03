//! 書き込める子 agent の作業フォルダ排他。読み取り専用の子は対象にしない。
use kotoyose_domain::Placement;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

/// 排他の単位。実行マシンと正規化したフォルダの組。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct LockKey {
    machine: String,
    cwd: String,
}

impl LockKey {
    /// local と isolated は同じ Host 上のフォルダを指すので、同じマシンとして扱う。
    pub(super) fn new(placement: &Placement, cwd: &str) -> Self {
        let machine = match placement {
            Placement::Local | Placement::Isolated => "host".to_owned(),
            Placement::Child(name) => format!("child:{name}"),
        };
        Self {
            machine,
            cwd: cwd.to_owned(),
        }
    }

    pub(super) fn cwd(&self) -> &str {
        &self.cwd
    }
}

/// 保持中の排他の集合。
#[derive(Default)]
pub(super) struct Locks {
    held: Mutex<HashSet<LockKey>>,
}

/// 取得した排他。破棄すると解放するので、完了・失敗・取り消し・親の終了のどの経路でも残らない。
pub(super) struct LockGuard {
    locks: Arc<Locks>,
    keys: Vec<LockKey>,
}

impl Locks {
    /// 全部取れたときだけ取得する。ひとつでも保持中なら何も取らず、その鍵を返す。
    pub(super) fn acquire(self: &Arc<Self>, keys: Vec<LockKey>) -> Result<LockGuard, LockKey> {
        let mut held = self.held.lock().unwrap();
        if let Some(taken) = keys.iter().find(|key| held.contains(*key)) {
            return Err(taken.clone());
        }
        held.extend(keys.iter().cloned());
        Ok(LockGuard {
            locks: self.clone(),
            keys,
        })
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.held.lock().unwrap().len()
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let mut held = self.locks.held.lock().unwrap();
        for key in &self.keys {
            held.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(placement: Placement, cwd: &str) -> LockKey {
        LockKey::new(&placement, cwd)
    }

    #[test]
    fn same_machine_and_folder_exclude_and_release_on_drop() {
        let locks = Arc::new(Locks::default());
        let first = locks.acquire(vec![key(Placement::Local, "/work")]).unwrap();
        // isolated は同じ Host なので local と衝突する。
        let taken = locks
            .acquire(vec![key(Placement::Isolated, "/work")])
            .err()
            .unwrap();
        assert_eq!(taken.cwd(), "/work");
        // マシンが違えば同じパスでも別の排他。
        let child = locks
            .acquire(vec![key(Placement::Child("a".into()), "/work")])
            .unwrap();
        assert_eq!(locks.len(), 2);
        drop(first);
        assert!(locks.acquire(vec![key(Placement::Local, "/work")]).is_ok());
        drop(child);
    }

    #[test]
    fn acquire_is_all_or_nothing() {
        let locks = Arc::new(Locks::default());
        let _held = locks.acquire(vec![key(Placement::Local, "/b")]).unwrap();
        let failed = locks.acquire(vec![
            key(Placement::Local, "/a"),
            key(Placement::Local, "/b"),
        ]);
        assert!(failed.is_err());
        assert_eq!(locks.len(), 1);
    }
}
