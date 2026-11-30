//! 真正调用状态发布入口，再用闸门改变线程顺序；不靠睡眠猜测哪个发布先完成。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use assemble_client::Client;
use assemble_protocol::origin::ServerOrigin;
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::{Notification, NotificationKind, Planner};
use assemble_protocol::system_notifications::{SystemNotificationContent, SystemNotificationRead};
use tauri::{Listener, Manager};

use super::{SnapshotRevision, Stage};
use crate::state::{
    AccountView, AppState, DeviceView, Notifier, SNAPSHOT_EVENT, SessionView, Settings, Snapshot,
};

type Shell = AppState<tauri::test::MockRuntime>;
type Records = Arc<Mutex<Vec<Snapshot>>>;
const PATIENCE: Duration = Duration::from_secs(5);

struct Quiet;
impl Notifier for Quiet {
    fn received(&self, _: i32, _: &str, _: &str, _: bool) {}
    fn reminder(&self, _: i32, _: &str, _: &str) {}
}

fn app() -> tauri::App<tauri::test::MockRuntime> {
    let app = tauri::test::mock_app();
    let state = Shell::new(
        app.handle().clone(),
        Client::new(ServerOrigin::development()).unwrap(),
        None,
        Settings::default(),
        std::env::temp_dir().join("assemble-snapshot-test-downloads"),
        Arc::new(Quiet),
    );
    app.manage(state);
    app
}

fn record(app: &tauri::App<tauri::test::MockRuntime>) -> Records {
    let records: Records = Arc::default();
    let sink = Arc::clone(&records);
    app.listen(SNAPSHOT_EVENT, move |event| {
        sink.lock()
            .unwrap()
            .push(serde_json::from_str(event.payload()).unwrap());
    });
    records
}

fn pause_once(state: &Shell, checkpoint: Stage) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, waiting) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let first = AtomicBool::new(true);
    *state.snapshot_order.hook.lock().unwrap() = Some(Arc::new(move |current| {
        if current == checkpoint && first.swap(false, Ordering::SeqCst) {
            entered.send(()).unwrap();
            released.lock().unwrap().recv_timeout(PATIENCE).unwrap();
        }
    }));
    (waiting, release)
}

fn signed_in() -> SessionView {
    SessionView::SignedIn {
        account: AccountView {
            id: "account-one".into(),
            username: "snapshot-test".into(),
            display_name: "Test".into(),
            email: None,
            avatar_url: None,
        },
        device: DeviceView {
            id: "device-one".into(),
            name: "Test device".into(),
            platform: "macos".into(),
            online: false,
        },
    }
}

#[test]
fn revisions_are_canonical_decimal_strings_and_keep_all_u64_bits() {
    for number in [0, 1, 9_007_199_254_740_993, u64::MAX] {
        let text = format!("\"{number}\"");
        let revision: SnapshotRevision = serde_json::from_str(&text).unwrap();
        assert_eq!(revision.0, number);
        assert_eq!(revision.to_string(), number.to_string());
        assert_eq!(serde_json::to_string(&revision).unwrap(), text);
    }
    for invalid in [
        "0",
        "null",
        "\"\"",
        "\"00\"",
        "\"01\"",
        "\"+1\"",
        "\"-1\"",
        "\" 1\"",
        "\"1.0\"",
        "\"18446744073709551616\"",
    ] {
        assert!(
            serde_json::from_str::<SnapshotRevision>(invalid).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn rpc_and_event_captures_share_a_counter_and_no_op_mutations_emit_nothing() {
    let app = app();
    let state = app.state::<Shell>();
    let records = record(&app);
    let first = state.snapshot();
    state.set_reachable(true);
    let event = records.lock().unwrap()[0].clone();
    assert!(first.revision < event.revision);
    let direct = state.snapshot();
    assert!(event.revision < direct.revision);
    state.set_reachable(true);
    assert_eq!(records.lock().unwrap().len(), 1);
    assert_eq!(state.snapshot().revision.0, direct.revision.0 + 1);
}

#[test]
fn concurrent_publishers_emit_in_capture_order_even_when_the_first_emit_is_held() {
    let app = app();
    let state = app.state::<Shell>();
    let records = record(&app);
    let (entered, release) = pause_once(&state, Stage::BeforeEmit);
    std::thread::scope(|threads| {
        let first = threads.spawn(|| state.set_notice(Some(crate::state::Notice::info("first"))));
        entered.recv_timeout(PATIENCE).unwrap();
        // 第二次调用在第一条 emit 阻塞时仍能捕获并排队；不得越过第一条发送。
        state.set_notice(Some(crate::state::Notice::info("second")));
        assert_eq!(*records.lock().unwrap(), Vec::<Snapshot>::new());
        release.send(()).unwrap();
        first.join().unwrap();
    });
    let events = records.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].notice.as_ref().unwrap().message, "first");
    assert_eq!(events[1].notice.as_ref().unwrap().message, "second");
    assert!(events[0].revision < events[1].revision);
}

#[test]
fn a_delayed_publisher_recaptures_logged_out_state_and_cannot_mutate_inbox_as_the_old_account() {
    let app = app();
    let state = app.state::<Shell>();
    state.set_session(signed_in());
    let records = record(&app);
    let (entered, release) = pause_once(&state, Stage::BeforeLock);
    std::thread::scope(|threads| {
        let old = threads.spawn(|| {
            state.set_planner(Some(Planner {
                revision: assemble_protocol::agenda::Revision::ZERO,
                navigation: Vec::new(),
                schedules: Vec::new(),
                reminders: Vec::new(),
                notifications: vec![Notification {
                    id: "private-note".into(),
                    kind: NotificationKind::Reminder,
                    title: "old-account-private-title".into(),
                    body: None,
                    schedule_id: None,
                    reminder_id: Some("old-reminder".into()),
                    occurrence_at: None,
                    raised_at: Timestamp::now(),
                }],
            }));
        });
        entered.recv_timeout(PATIENCE).unwrap();
        state.end_session();
        state.set_session(SessionView::SignedOut);
        state.record_session_expired();
        let expired = state.refresh_system_notifications();
        assert!(
            expired
                .system_notifications
                .items
                .iter()
                .any(
                    |item| matches!(item.content, SystemNotificationContent::SessionExpired)
                        && item.resolved_at.is_none()
                )
        );
        release.send(()).unwrap();
        old.join().unwrap();
    });
    let events = records.lock().unwrap();
    let final_event = events.last().unwrap();
    assert_eq!(final_event.session, SessionView::SignedOut);
    assert!(final_event.planner.is_none());
    assert!(
        final_event
            .system_notifications
            .items
            .iter()
            .any(
                |item| matches!(item.content, SystemNotificationContent::SessionExpired)
                    && item.resolved_at.is_none()
            )
    );
    assert!(
        !serde_json::to_string(&*events)
            .unwrap()
            .contains("old-account-private-title")
    );
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].revision < pair[1].revision)
    );
}

#[test]
fn inbox_only_read_and_refresh_get_new_revisions_and_return_the_emitted_packet() {
    let app = app();
    let state = app.state::<Shell>();
    let directory = tempfile::tempdir().unwrap();
    state.attach_system_notifications(directory.path().join("notifications.json"));
    let records = record(&app);
    state.record_session_expired();
    let before = state.refresh_system_notifications();
    let item = before.system_notifications.items.first().unwrap();
    let after = state
        .read_system_notifications(&[SystemNotificationRead {
            id: item.id.clone(),
            revision: item.revision,
        }])
        .unwrap();
    assert!(before.revision < after.revision);
    assert!(after.system_notifications.items[0].read_at.is_some());
    assert_eq!(
        records.lock().unwrap().last().unwrap().revision,
        after.revision
    );
    assert_eq!(before.session, after.session);
    assert_eq!(before.service, after.service);
}

#[test]
fn a_late_rpc_response_keeps_its_earlier_capture_revision_after_logout() {
    let app = app();
    let state = app.state::<Shell>();
    state.set_session(signed_in());
    let records = record(&app);
    let (captured, ready) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    std::thread::scope(|threads| {
        let shell = state.inner();
        let rpc = threads.spawn(move || {
            let packet = shell.snapshot();
            captured.send(()).unwrap();
            released.recv_timeout(PATIENCE).unwrap();
            packet
        });
        ready.recv_timeout(PATIENCE).unwrap();
        state.set_session(SessionView::SignedOut);
        let event_revision = records.lock().unwrap().last().unwrap().revision;
        release.send(()).unwrap();
        let late = rpc.join().unwrap();
        assert!(matches!(late.session, SessionView::SignedIn { .. }));
        assert!(
            late.revision < event_revision,
            "a delayed RPC cannot acquire a newer identity at delivery"
        );
    });
}

#[test]
fn native_event_listeners_can_recapture_and_publish_without_holding_any_state_lock() {
    let app = app();
    let state = app.state::<Shell>();
    state.set_session(signed_in());
    let records = record(&app);
    let handle = app.handle().clone();
    let once = AtomicBool::new(true);
    let listener = app.listen(SNAPSHOT_EVENT, move |_| {
        if !once.swap(false, Ordering::SeqCst) {
            return;
        }
        let state = handle.state::<Shell>();
        assert!(state.view.try_lock().is_ok());
        assert!(state.system_inbox.try_lock().is_ok());
        assert!(state.transfer_history.try_lock().is_ok());
        assert!(state.recovery.try_lock().is_ok());
        assert_eq!(state.snapshot().session, signed_in());
        state.set_session(SessionView::SignedOut);
        state.set_session(signed_in());
    });
    state.set_reachable(true);
    app.unlisten(listener);
    let events = records.lock().unwrap();
    assert_eq!(events.len(), 3);
    assert!(matches!(events[0].session, SessionView::SignedIn { .. }));
    assert_eq!(events[1].session, SessionView::SignedOut);
    assert!(matches!(events[2].session, SessionView::SignedIn { .. }));
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].revision < pair[1].revision)
    );
}
