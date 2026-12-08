use super::*;

#[test]
fn apply_failed_swap_keeps_old_binary() {
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("kotoyose-server");
    let staged = temp.path().join("staged");
    fs::write(&exe, b"old").unwrap();
    fs::write(&staged, b"new").unwrap();
    let result = swap(
        &exe,
        &staged,
        |_, _| Err(std::io::ErrorKind::PermissionDenied.into()),
        File::sync_all,
    );
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(exe).unwrap(), b"old");
}

#[cfg(unix)]
#[test]
fn failed_backup_copy_removes_temporary_file() {
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("kotoyose-server");
    fs::create_dir(&exe).unwrap();
    let result = swap(
        &exe,
        &temp.path().join("staged"),
        |_, _| unreachable!(),
        File::sync_all,
    );
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::IsADirectory);
    assert!(!suffix(&exe, ".previous.tmp").exists());
    assert!(!suffix(&exe, ".previous").exists());
}

#[test]
fn apply_directory_sync_failure_keeps_successful_swap() {
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("kotoyose-server");
    let staged = temp.path().join("staged");
    fs::write(&exe, b"old").unwrap();
    fs::write(&staged, b"new").unwrap();
    swap(
        &exe,
        &staged,
        |from, to| fs::rename(from, to),
        |_| {
            assert_eq!(fs::read(&exe).unwrap(), b"new");
            Err(std::io::ErrorKind::PermissionDenied.into())
        },
    )
    .unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"new");
    assert_eq!(fs::read(suffix(&exe, ".previous")).unwrap(), b"old");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod apply {
    use super::*;
    use kotoyose_sources::policy::{Endpoints, Limits};

    fn ready(
        supervised: bool,
    ) -> (
        tempfile::TempDir,
        Arc<HostUpdate>,
        Arc<TurnRegistry>,
        Arc<WorkGauge>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("kotoyose-server");
        fs::write(&exe, b"old").unwrap();
        let update = Arc::new(HostUpdate::new(
            exe,
            SourceHttp::new(Endpoints::releases(), Limits::DEFAULT),
            REPOSITORY.into(),
            supervised,
        ));
        let staging = update.staging().unwrap();
        fs::create_dir(&staging).unwrap();
        fs::write(staging.join("kotoyose-server"), b"new").unwrap();
        update.state.lock().unwrap().phase = Phase::Ready;
        (temp, update, Arc::default(), Arc::default())
    }

    #[tokio::test]
    async fn automatic_check_failure_preserves_phase_and_manual_failure_is_visible() {
        let (_temp, update, _, _) = ready(false);
        let mut update = Arc::into_inner(update).unwrap();
        update.repository = "invalid repository".into();
        update.state.lock().unwrap().phase = Phase::Available;
        update.check_release(CheckKind::Automatic).await.unwrap();
        let view = update.view(0).await;
        assert_eq!(view["phase"], "available");
        assert!(view["error"].is_null());
        assert!(view["check_error"].is_string());
        assert!(view["checked_at"].is_null());

        update.check().await;
        let view = update.view(0).await;
        assert_eq!(view["phase"], "failed");
        assert!(view["error"].is_string());
    }

    #[tokio::test]
    async fn download_panic_recovers_downloading_phase() {
        let (_temp, update, _, _) = ready(false);
        update.state.lock().unwrap().phase = Phase::Downloading;
        let guard = DownloadGuard(Some(update.clone()));
        let result = tokio::spawn(async move {
            let _guard = guard;
            panic!("injected download panic");
        })
        .await;
        assert!(result.unwrap_err().is_panic());
        let view = update.view(0).await;
        assert_eq!(view["phase"], "failed");
        assert!(view["error"].is_string());
    }

    fn live(registry: &TurnRegistry) -> Arc<crate::turns::LiveTurn> {
        let meta = crate::turns::TurnMeta {
            owner: "owner".into(),
            conversation_key: "conversation".into(),
            interaction_id: 1,
            model: "model".into(),
            request_id: "request".into(),
            context_breakdown: None,
            requested_pool: None,
            origin_child: false,
            turn_origin: None,
            wake_notices: None,
        };
        let lease = registry
            .reserve(&meta.owner, &meta.conversation_key)
            .unwrap();
        registry.start_reserved(meta, lease, |mut cancel, _| {
            Box::pin(async_stream::stream! {
                let _ = cancel.wait_for(|cancelled| *cancelled).await;
                yield crate::turns::cancelled_event();
            })
        })
    }

    async fn phase(update: &HostUpdate, wanted: &str) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while update.view(0).await["phase"] != wanted {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn running_count_counts_only_unfinished_turns() {
        let turns = TurnRegistry::default();
        let turn = live(&turns);
        assert_eq!(turns.running_count(), 1);
        assert_eq!(turns.cancel_all(), 1);
        tokio::time::timeout(Duration::from_secs(5), turn.wait_end())
            .await
            .unwrap();
        assert_eq!(turns.running_count(), 0);
    }

    #[tokio::test]
    async fn cancel_all_cancels_running_turns() {
        let turns = TurnRegistry::default();
        let turn = live(&turns);
        assert_eq!(turns.cancel_all(), 1);
        assert_eq!(turns.cancel_all(), 0);
        tokio::time::timeout(Duration::from_secs(5), turn.wait_end())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn apply_swaps_and_keeps_previous() {
        let (_temp, update, turns, work) = ready(false);
        update.start_apply(turns, work, false).unwrap();
        phase(&update, "installed").await;
        assert_eq!(fs::read(&update.executable).unwrap(), b"new");
        assert_eq!(
            fs::read(suffix(&update.executable, ".previous")).unwrap(),
            b"old"
        );
    }

    #[tokio::test]
    async fn apply_waits_for_running_turns_then_swaps() {
        let (_temp, update, turns, work) = ready(false);
        let _turn = live(&turns);
        update.start_apply(turns.clone(), work, false).unwrap();
        tokio::task::yield_now().await;
        phase(&update, "waiting").await;
        assert_eq!(fs::read(&update.executable).unwrap(), b"old");
        assert_eq!(turns.cancel_all(), 1);
        phase(&update, "installed").await;
    }

    #[tokio::test]
    async fn apply_waits_for_attached_work_too() {
        let (_temp, update, turns, work) = ready(false);
        let attached = work.enter().unwrap();
        update.start_apply(turns, work, false).unwrap();
        tokio::task::yield_now().await;
        phase(&update, "waiting").await;
        assert_eq!(fs::read(&update.executable).unwrap(), b"old");
        drop(attached);
        phase(&update, "installed").await;
    }

    #[tokio::test]
    async fn apply_interrupt_escalates_from_waiting() {
        let (_temp, update, turns, work) = ready(false);
        let _turn = live(&turns);
        update
            .start_apply(turns.clone(), work.clone(), false)
            .unwrap();
        phase(&update, "waiting").await;
        update.start_apply(turns.clone(), work, true).unwrap();
        phase(&update, "installed").await;
        assert_eq!(turns.running_count(), 0);
    }

    #[tokio::test]
    async fn interrupt_from_ready_or_waiting_drains_and_cannot_be_cancelled() {
        for escalate in [false, true] {
            let (_temp, update, turns, work) = ready(false);
            let attached = work.enter().unwrap();
            let live = live(&turns);
            if escalate {
                update
                    .start_apply(turns.clone(), work.clone(), false)
                    .unwrap();
                assert!(work.enter().is_ok());
                assert_eq!(update.view(2).await["interrupting"], false);
            }

            update
                .start_apply(turns.clone(), work.clone(), true)
                .unwrap();
            assert!(work.enter().is_err());
            assert!(!update.cancel_wait());
            assert!(update.start_apply(turns, work.clone(), true).is_err());
            let view = update.view(2).await;
            assert_eq!(view["phase"], "waiting");
            assert_eq!(view["interrupting"], true);
            tokio::time::timeout(Duration::from_secs(5), live.wait_end())
                .await
                .unwrap();
            assert!(live.cancelled_for_update());

            drop(attached);
            phase(&update, "installed").await;
            assert_eq!(update.view(0).await["interrupting"], false);
            assert!(work.enter().is_ok());
        }
    }

    #[tokio::test]
    async fn cancel_wait_returns_to_ready() {
        let (_temp, update, turns, work) = ready(false);
        let attached = work.enter().unwrap();
        update
            .start_apply(turns.clone(), work.clone(), false)
            .unwrap();
        assert!(update.cancel_wait());
        phase(&update, "ready").await;
        update.start_apply(turns, work, false).unwrap();
        drop(attached);
        phase(&update, "installed").await;
    }

    #[tokio::test]
    async fn unsupervised_apply_ends_installed_without_restart() {
        let (_temp, update, turns, work) = ready(false);
        update.start_apply(turns, work.clone(), false).unwrap();
        phase(&update, "installed").await;
        assert!(!*update.restart.borrow());
        assert!(work.enter().is_ok());
    }

    #[tokio::test]
    async fn supervised_apply_requests_restart() {
        let (_temp, update, turns, work) = ready(true);
        update.start_apply(turns, work.clone(), false).unwrap();
        tokio::time::timeout(Duration::from_secs(5), update.restart_requested())
            .await
            .unwrap();
        assert!(work.enter().is_err());
        assert_eq!(fs::read(&update.executable).unwrap(), b"new");
    }
}
