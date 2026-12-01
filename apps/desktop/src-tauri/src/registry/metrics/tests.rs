//! 用受控单调时间检查展示口径；真实私有账本验证观察值不会变成额外磁盘写入。
use std::{
    fs::{File, FileTimes},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::*;
use crate::{
    registry::Destination, transfer_history::HistoryStore, transfer_recovery::RecoveryStore,
};

fn metrics(observation: &mut Observation, now: Instant) -> TransferMetrics {
    observation.update(now, 1_024);
    observation.view.clone().unwrap()
}

#[test]
fn pause_freezes_elapsed_resume_counts_only_new_bytes_waiting_counts_and_completion_freezes() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut observation = Observation::default();
    observation.stage(TransferStage::Uploading, at(0), 0);
    observation
        .meter
        .as_mut()
        .unwrap()
        .observe(Duration::from_secs(1), 256, 1_024);
    assert_eq!(metrics(&mut observation, at(1)).bytes_per_second, Some(256));

    observation.stage(TransferStage::Paused, at(2), 0);
    let paused = metrics(&mut observation, at(100));
    assert_eq!(paused.elapsed_ms, 2_000);
    assert_eq!(paused.transferred_bytes, 256);
    assert_eq!(paused.bytes_per_second, None);

    observation.stage(TransferStage::Uploading, at(102), 256);
    let resumed = metrics(&mut observation, at(102));
    assert_eq!(resumed.elapsed_ms, 2_000);
    assert_eq!(resumed.transferred_bytes, 256);
    assert_eq!(resumed.bytes_per_second, None);
    observation
        .meter
        .as_mut()
        .unwrap()
        .observe(Duration::from_secs(1), 512, 1_024);
    assert_eq!(
        metrics(&mut observation, at(103)).bytes_per_second,
        Some(256)
    );

    observation.stage(TransferStage::Waiting, at(104), 0);
    let waiting = metrics(&mut observation, at(109));
    assert_eq!(waiting.stage, TransferStage::Waiting);
    assert_eq!(waiting.elapsed_ms, 9_000);
    assert_eq!(waiting.bytes_per_second, None);
    observation.stage(TransferStage::Complete, at(110), 0);
    let completed = metrics(&mut observation, at(200));
    assert_eq!(completed.elapsed_ms, 10_000);
    assert_eq!(completed.transferred_bytes, 1_024);
    assert_eq!(completed.bytes_per_second, None);
}

#[test]
fn idle_refresh_hides_stale_speed_without_needing_another_progress_callback() {
    let start = Instant::now();
    let mut observation = Observation::default();
    observation.stage(TransferStage::Downloading, start, 512);
    observation
        .meter
        .as_mut()
        .unwrap()
        .observe(Duration::from_secs(1), 768, 1_024);
    assert_eq!(
        metrics(&mut observation, start + Duration::from_secs(1)).bytes_per_second,
        Some(256)
    );
    let stalled = metrics(&mut observation, start + Duration::from_secs(5));
    assert_eq!(stalled.transferred_bytes, 768);
    assert_eq!(stalled.bytes_per_second, None);
}

fn queue(registry: &mut Registry, directory: &Path) -> String {
    registry
        .queue(
            Destination::Drive,
            vec![assemble_client::OutgoingFile {
                path: directory.join("sample.bin"),
                size: 1_024,
                sha256: "a".repeat(64),
            }],
        )
        .remove(0)
}

#[test]
fn old_completed_history_keeps_metrics_unknown_instead_of_inventing_time_or_speed() {
    let directory = tempfile::tempdir().unwrap();
    let mut registry = Registry::default();
    let id = queue(&mut registry, directory.path());
    registry.begin_send(&id).unwrap();
    registry.refresh_metrics(Instant::now());
    assert!(registry.views()[0].metrics.is_some());
    assert!(registry.drive_uploaded(&id));
    registry.refresh_metrics(Instant::now());
    let history = registry.history("https://example.test", "alice");
    let encoded = serde_json::to_string(&history).unwrap();
    assert!(!encoded.contains("metrics"));
    let mut restored = Registry::from_history(
        serde_json::from_str(&encoded).unwrap(),
        "https://example.test",
        "alice",
    );
    restored.refresh_metrics(Instant::now() + Duration::from_secs(100));
    assert_eq!(restored.views()[0].phase, TransferPhase::Complete);
    assert_eq!(restored.views()[0].metrics, None);
}

fn old_mtime(path: &Path) -> SystemTime {
    // 2000-01-01T00:00:00Z，确保是否重写不依赖文件系统的当前时间精度。
    let time = UNIX_EPOCH + Duration::from_hours(262_968);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
    // 使用文件系统实际表示的时间，兼容不同平台的时间精度，无需 sleep。
    std::fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn metrics_only_changes_do_not_rewrite_recovery_or_history_files() {
    let directory = tempfile::tempdir().unwrap();
    let recovery_path = directory.path().join("recovery.json");
    let history_path = directory.path().join("history.json");
    let mut registry = Registry::default();
    let mut history = HistoryStore::new("https://example.test");
    history.attach(history_path.clone());
    history.restore("alice", &mut registry).unwrap();
    let mut recovery = RecoveryStore::new("https://example.test");
    recovery.attach(recovery_path.clone()).unwrap();
    recovery
        .restore("alice", "device-a", &mut registry)
        .unwrap();
    let id = queue(&mut registry, directory.path());
    registry.begin_send(&id).unwrap();
    let start = Instant::now();
    registry.refresh_metrics(start);
    recovery.persist(&registry).unwrap();
    history.persist(&registry).unwrap();
    let before = registry.recovery();
    let recovery_bytes = std::fs::read(&recovery_path).unwrap();
    let history_bytes = std::fs::read(&history_path).unwrap();
    let recovery_time = old_mtime(&recovery_path);
    let history_time = old_mtime(&history_path);

    registry.refresh_metrics(start + Duration::from_secs(10));
    assert_eq!(
        registry.views()[0].metrics.as_ref().unwrap().elapsed_ms,
        10_000
    );
    assert_eq!(registry.recovery(), before);
    recovery.persist(&registry).unwrap();
    history.persist(&registry).unwrap();
    assert_eq!(std::fs::read(&recovery_path).unwrap(), recovery_bytes);
    assert_eq!(std::fs::read(&history_path).unwrap(), history_bytes);
    assert_eq!(
        std::fs::metadata(&recovery_path)
            .unwrap()
            .modified()
            .unwrap(),
        recovery_time
    );
    assert_eq!(
        std::fs::metadata(&history_path)
            .unwrap()
            .modified()
            .unwrap(),
        history_time
    );
}
