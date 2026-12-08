use std::sync::{Arc, Mutex};

/// 更新時の受付と実行中の作業を同じロックで管理する。
#[derive(Default)]
pub struct WorkGauge(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    count: usize,
    draining: bool,
}

/// 作業の終了または破棄でカウントを解放する。
pub struct WorkGuard(Arc<Mutex<State>>);

/// 更新のために新しい作業を受け付けられない。
#[derive(Debug)]
pub struct Draining;

impl WorkGauge {
    /// アイドル判定に含める作業を予約する。
    pub fn enter(&self) -> Result<WorkGuard, Draining> {
        let mut state = self.0.lock().unwrap();
        if state.draining {
            return Err(Draining);
        }
        state.count += 1;
        Ok(WorkGuard(self.0.clone()))
    }

    /// 予約中の作業数を返す。
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().count
    }

    /// 新しい作業の受付を切り替える。
    pub fn drain(&self, on: bool) {
        self.0.lock().unwrap().draining = on;
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.0.lock().unwrap().draining
    }

    pub(crate) fn drain_if_idle(&self, registry_idle: impl FnOnce() -> bool) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.count == 0 && registry_idle() {
            state.draining = true;
            return true;
        }
        false
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        self.0.lock().unwrap().count -= 1;
    }
}

impl Draining {
    pub(crate) const MESSAGE: &'static str = "Kotoyose is restarting for an update.";

    pub(crate) fn http(self) -> crate::error::AppError {
        crate::error::AppError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, Self::MESSAGE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_gauge_counts_guards_and_refuses_while_draining() {
        let work = WorkGauge::default();
        let guard = work.enter().unwrap();
        work.drain(true);
        assert!(work.enter().is_err());
        assert_eq!(work.count(), 1);
        drop(guard);
        assert_eq!(work.count(), 0);
        work.drain(false);
        assert!(work.enter().is_ok());
    }
}
