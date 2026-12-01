//! Provider 状態のキャッシュ。期限切れの値は、再確認が終わるまでの表示用に残す。

use kotoyose_domain::{Connection, Placement};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const FRESH_SUCCESS: Duration = Duration::from_secs(300);
const FRESH_FAILURE: Duration = Duration::from_secs(30);
const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

struct Entry {
    stored: Instant,
    stale: bool,
    value: Value,
}

/// 参照結果。`Stale` は表示には使えるが、再確認が必要。
pub(crate) enum Lookup {
    Fresh(Value),
    Stale(Value),
    Missing,
}

/// probe 開始時点の無効化状況。開始後に無効化された結果は保存しない。
#[derive(Clone, Copy)]
pub(crate) struct Ticket {
    all: u64,
    connection: u64,
}

/// 接続 ID・定義・配置・Child の接続有無ごとの状態。
#[derive(Default)]
pub(crate) struct ProbeCache {
    cleared: u64,
    invalidated: HashMap<String, u64>,
    entries: HashMap<String, Entry>,
}

fn key_prefix(id: &str) -> String {
    format!("[{},", serde_json::to_string(id).expect("id"))
}

pub(crate) fn key(id: &str, conn: &Connection, on: &Placement, child_online: bool) -> String {
    serde_json::to_string(&(id, conn, on, child_online)).expect("cache key")
}

impl ProbeCache {
    /// 成功は 5 分、失敗は 30 秒間を新しい値として扱う。
    pub(crate) fn lookup(&self, key: &str) -> Lookup {
        self.lookup_at(key, Instant::now())
    }

    fn lookup_at(&self, key: &str, now: Instant) -> Lookup {
        let Some(entry) = self.entries.get(key) else {
            return Lookup::Missing;
        };
        let ttl = if entry.value["last_error"].is_null() {
            FRESH_SUCCESS
        } else {
            FRESH_FAILURE
        };
        if !entry.stale && now.saturating_duration_since(entry.stored) < ttl {
            Lookup::Fresh(entry.value.clone())
        } else {
            Lookup::Stale(entry.value.clone())
        }
    }

    pub(crate) fn ticket(&self, id: &str) -> Ticket {
        Ticket {
            all: self.cleared,
            connection: self.invalidated.get(id).copied().unwrap_or_default(),
        }
    }

    pub(crate) fn store(&mut self, ticket: Ticket, id: &str, key: String, value: Value) {
        let current = self.ticket(id);
        if (ticket.all, ticket.connection) != (current.all, current.connection) {
            return;
        }
        self.entries
            .retain(|_, entry| entry.stored.elapsed() < RETENTION);
        self.entries.insert(
            key,
            Entry {
                stored: Instant::now(),
                stale: false,
                value,
            },
        );
    }

    /// 全接続の値を捨てる。設定や秘密値が変わった場合に使う。
    pub(crate) fn clear(&mut self) {
        self.cleared += 1;
        self.entries.clear();
    }

    /// 1 接続の値を捨てる。
    pub(crate) fn invalidate(&mut self, id: &str) {
        *self.invalidated.entry(id.to_owned()).or_default() += 1;
        let prefix = key_prefix(id);
        self.entries.retain(|key, _| !key.starts_with(&prefix));
    }

    /// 表示用の値を残したまま、全接続を再確認の対象にする。
    pub(crate) fn mark_stale(&mut self) {
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn put(cache: &mut ProbeCache, id: &str, value: Value) -> String {
        let key = format!("{}1]", key_prefix(id));
        cache.store(cache.ticket(id), id, key.clone(), value);
        key
    }

    #[test]
    fn failures_expire_sooner_and_expired_values_remain_readable() {
        let mut cache = ProbeCache::default();
        let ok = put(&mut cache, "ok", json!({"auth":"ok"}));
        let failed = put(&mut cache, "failed", json!({"last_error":"failed"}));
        let now = Instant::now();
        let later = now + FRESH_FAILURE;
        assert!(matches!(cache.lookup_at(&failed, now), Lookup::Fresh(_)));
        assert!(matches!(cache.lookup_at(&failed, later), Lookup::Stale(_)));
        assert!(matches!(cache.lookup_at(&ok, later), Lookup::Fresh(_)));
        assert!(matches!(
            cache.lookup_at(&ok, now + FRESH_SUCCESS),
            Lookup::Stale(_)
        ));
        cache.mark_stale();
        assert!(matches!(cache.lookup(&ok), Lookup::Stale(v) if v["auth"] == "ok"));
    }

    #[test]
    fn results_started_before_an_invalidation_are_discarded() {
        let mut cache = ProbeCache::default();
        let first = put(&mut cache, "first", json!({}));
        let second = put(&mut cache, "second", json!({}));
        let old_first = cache.ticket("first");
        let old_second = cache.ticket("second");
        cache.invalidate("first");
        assert!(matches!(cache.lookup(&first), Lookup::Missing));
        assert!(matches!(cache.lookup(&second), Lookup::Fresh(_)));
        cache.store(old_first, "first", first.clone(), json!({}));
        assert!(matches!(cache.lookup(&first), Lookup::Missing));
        cache.clear();
        cache.store(old_second, "second", second.clone(), json!({}));
        assert!(matches!(cache.lookup(&second), Lookup::Missing));
    }
}
