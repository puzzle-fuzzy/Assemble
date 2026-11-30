//! 用可控回应和时钟检查交错，不依赖真实通知、钥匙串或等待固定毫秒数。

use std::collections::VecDeque;
use std::sync::Arc;

use assemble_protocol::schedule::{Notification, NotificationKind};
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::state::{SessionView, Settings, StreamState};

fn shell() -> tauri::State<'static, AppState<tauri::test::MockRuntime>> {
    super::tests::state_with(
        Settings::default(),
        Arc::new(super::tests::RecordingNotifier::default()),
    )
}

fn at(offset: i64) -> Timestamp {
    Timestamp::from_millis(1_800_000_000_000 + offset).unwrap()
}

fn listing(title: &str) -> Planner {
    Planner {
        revision: assemble_protocol::agenda::Revision::ZERO,
        navigation: Vec::new(),
        schedules: Vec::new(),
        reminders: Vec::new(),
        notifications: vec![Notification {
            id: "note-one".into(),
            kind: NotificationKind::Reminder,
            title: title.into(),
            body: None,
            schedule_id: None,
            reminder_id: Some("reminder-one".into()),
            occurrence_at: None,
            raised_at: at(0),
        }],
    }
}

/// 测试里的共同成功入口仍然模拟 HTTP 完成，不绕过请求和会话守卫。
pub(super) fn arrived_at(
    state: &AppState<tauri::test::MockRuntime>,
    session: &Session,
    planner: Planner,
    now: Timestamp,
) {
    let Some(started) = state.planner_request(session, false) else {
        return;
    };
    let request = started
        .drive
        .expect("the fixture has no other HTTP request");
    if let Some(finished) = state.planner_finished(session, request, Ok(planner), now) {
        if let Some(planner) = &finished.applied {
            announce(state, session, planner);
        }
        finished.notify();
    }
}

#[test]
fn the_same_list_received_again_gets_a_new_time_and_health_is_not_a_success() {
    let state = shell();
    let session = state.planner_session().unwrap();
    assert_eq!(state.snapshot().planner_sync, SyncView::default());
    state.set_reachable(true);
    state.set_stream(StreamState::Connected);
    assert_eq!(state.snapshot().planner_sync.last_applied_at, None);
    arrived_at(&state, &session, listing("same"), at(1));
    arrived_at(&state, &session, listing("same"), at(2));
    assert_eq!(state.snapshot().planner_sync.last_applied_at, Some(at(2)));
}

#[tokio::test]
async fn a_first_failure_is_distinct_from_an_empty_list_and_finishes_refreshing() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let first = state.planner_request(&session, false).unwrap();
    assert!(state.snapshot().planner_sync.refreshing);
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        || std::future::ready(Err(ClientError::Network)),
        || at(1),
    )
    .await;
    let snapshot = state.snapshot();
    assert!(snapshot.planner.is_none());
    assert_eq!(snapshot.planner_sync.last_applied_at, None);
    assert!(!snapshot.planner_sync.refreshing);
    assert_eq!(
        snapshot.planner_sync.last_error,
        Some(sync::SyncError::FetchFailed)
    );
    assert_eq!(*first.completion.borrow(), Some(Err(ClientError::Network)));
}

#[tokio::test]
async fn failure_keeps_the_previous_list_and_a_retry_can_succeed() {
    let state = shell();
    let session = state.planner_session().unwrap();
    arrived_at(&state, &session, listing("previous"), at(1));
    let first = state.planner_request(&session, false).unwrap();
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        || std::future::ready(Err(ClientError::Timeout)),
        || at(2),
    )
    .await;
    let snapshot = state.snapshot();
    assert_eq!(snapshot.planner.unwrap().notifications[0].title, "previous");
    assert_eq!(snapshot.planner_sync.last_applied_at, Some(at(1)));
    state.set_reachable(true);
    state.set_stream(StreamState::Connected);
    assert_eq!(
        state.snapshot().planner_sync.last_error,
        Some(sync::SyncError::FetchFailed)
    );
    let retry = state.planner_request(&session, false).unwrap();
    run_refresh(
        &state,
        &session,
        retry.drive.unwrap(),
        || std::future::ready(Ok(listing("retried"))),
        || at(3),
    )
    .await;
    let snapshot = state.snapshot();
    assert_eq!(snapshot.planner.unwrap().notifications[0].title, "retried");
    assert_eq!(
        snapshot.planner_sync,
        SyncView {
            last_applied_at: Some(at(3)),
            refreshing: false,
            last_error: None
        }
    );
}

#[tokio::test]
async fn repeated_refreshes_share_one_request_and_wait_for_its_actual_result() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let first = state.planner_request(&session, false).unwrap();
    let second = state.planner_request(&session, false).unwrap();
    assert!(second.drive.is_none());
    assert!(first.completion.borrow().is_none() && second.completion.borrow().is_none());
    let mut calls = 0;
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        || {
            calls += 1;
            std::future::ready(Ok(listing("shared")))
        },
        || at(1),
    )
    .await;
    assert_eq!(calls, 1);
    assert_eq!(*first.completion.borrow(), Some(Ok(())));
    assert_eq!(*second.completion.borrow(), Some(Ok(())));
    assert!(!state.snapshot().planner_sync.refreshing);
}

#[tokio::test]
async fn a_write_waits_for_one_coalesced_read_started_after_the_write() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let first = state.planner_request(&session, false).unwrap();
    let after_write = state.planner_request(&session, true).unwrap();
    let another_write = state.planner_request(&session, true).unwrap();
    assert!(after_write.drive.is_none() && another_write.drive.is_none());
    let mut calls = 0;
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        || {
            calls += 1;
            assert!(after_write.completion.borrow().is_none());
            std::future::ready(Ok(listing(if calls == 1 {
                "before write"
            } else {
                "after write"
            })))
        },
        || at(1),
    )
    .await;
    assert_eq!(calls, 2);
    assert_eq!(*after_write.completion.borrow(), Some(Ok(())));
    assert_eq!(*another_write.completion.borrow(), Some(Ok(())));
    assert_eq!(
        state.snapshot().planner.unwrap().notifications[0].title,
        "after write"
    );
}

#[tokio::test]
async fn invalidation_prevents_old_http_success_and_failure_from_writing_back() {
    for old in [Ok(listing("stale HTTP")), Err(ClientError::Network)] {
        let state = shell();
        let session = state.planner_session().unwrap();
        arrived_at(&state, &session, listing("last applied HTTP"), at(5));
        let first = state.planner_request(&session, false).unwrap();
        let (old_send, old_reply) = oneshot::channel();
        let (next_send, next_reply) = oneshot::channel();
        let mut replies = VecDeque::from([old_reply, next_reply]);
        let (entered, mut steps) = mpsc::unbounded_channel();
        let driver = run_refresh(
            &state,
            &session,
            first.drive.unwrap(),
            || {
                let reply = replies
                    .pop_front()
                    .expect("only one follow-up is coalesced");
                entered.send(()).unwrap();
                async move { reply.await.unwrap() }
            },
            || at(30),
        );
        let scenario = async {
            steps.recv().await.unwrap();
            state.planner_invalidated(&session).unwrap();
            state.planner_invalidated(&session).unwrap();
            old_send.send(old).unwrap();
            steps.recv().await.unwrap();
            assert_eq!(
                *first.completion.borrow(),
                Some(Err(ClientError::Cancelled))
            );
            let snapshot = state.snapshot();
            assert_eq!(
                snapshot.planner.unwrap().notifications[0].title,
                "last applied HTTP"
            );
            assert_eq!(snapshot.planner_sync.last_applied_at, Some(at(5)));
            assert_eq!(snapshot.planner_sync.last_error, None);
            assert!(snapshot.planner_sync.refreshing);
            next_send.send(Ok(listing("confirmed"))).unwrap();
        };
        tokio::join!(driver, scenario);
        assert_eq!(
            state.snapshot().planner.unwrap().notifications[0].title,
            "confirmed"
        );
        assert!(!state.snapshot().planner_sync.refreshing);
    }
}

#[tokio::test]
async fn a_delayed_unversioned_event_cannot_resurrect_deleted_content_or_claim_success() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let empty = Planner {
        revision: assemble_protocol::agenda::Revision::ZERO,
        navigation: Vec::new(),
        schedules: Vec::new(),
        reminders: Vec::new(),
        notifications: Vec::new(),
    };
    arrived_at(&state, &session, empty.clone(), at(20));
    // 旧事件里可能还有已经删掉的通知，运行时只传递失效信号，不把它的内容交给状态。
    let follow_up = state.planner_invalidated(&session).unwrap();
    let snapshot = state.snapshot();
    assert_eq!(
        snapshot.planner.unwrap().notifications,
        Vec::<NotificationView>::new()
    );
    assert_eq!(snapshot.planner_sync.last_applied_at, Some(at(20)));
    assert!(snapshot.planner_sync.refreshing);
    run_refresh(
        &state,
        &session,
        follow_up.drive.unwrap(),
        || std::future::ready(Ok(empty.clone())),
        || at(30),
    )
    .await;
    assert_eq!(
        state.snapshot().planner.unwrap().notifications,
        Vec::<NotificationView>::new()
    );
    assert_eq!(state.snapshot().planner_sync.last_applied_at, Some(at(30)));
}

#[test]
fn replacing_the_session_after_apply_prevents_old_notification_side_effects() {
    let notifier = Arc::new(super::tests::RecordingNotifier::default());
    let state = super::tests::state_with(Settings::default(), Arc::clone(&notifier));
    let old = state.planner_session().unwrap();
    let first = state.planner_request(&old, false).unwrap();
    let finished = state
        .planner_finished(
            &old,
            first.drive.unwrap(),
            Ok(listing("old private title")),
            at(1),
        )
        .unwrap();
    state.end_session();
    state.begin_session();
    announce(&state, &old, finished.applied.as_ref().unwrap());
    assert_eq!(super::tests::shown(&notifier), Vec::<String>::new());
    assert!(!state.settings().delivered.contains("note-one"));
    assert!(!state.track_notification(&old, 20, "note-one"));
    assert_eq!(state.notification_for_handle(20), None);
    state.notify_reminder(&old, 20, "old private title", "old body");
    assert_eq!(super::tests::shown(&notifier), Vec::<String>::new());
    finished.notify();
}

#[tokio::test]
async fn cancelled_requests_finish_without_inventing_a_fetch_failure() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let first = state.planner_request(&session, false).unwrap();
    session.cancel.cancel();
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        std::future::pending,
        || at(1),
    )
    .await;
    assert!(!state.snapshot().planner_sync.refreshing);
    assert_eq!(state.snapshot().planner_sync.last_error, None);
}

#[tokio::test]
async fn switching_sessions_drops_old_success_failure_and_events() {
    for result in [Ok(listing("old")), Err(ClientError::Timeout)] {
        let state = shell();
        let old = state.planner_session().unwrap();
        let first = state.planner_request(&old, false).unwrap();
        state.end_session();
        state.begin_session();
        let current = state.planner_session().unwrap();
        arrived_at(&state, &current, listing("new account"), at(20));
        arrived_at(&state, &old, listing("old event"), at(30));
        let finished = state.planner_finished(&old, first.drive.unwrap(), result, at(40));
        assert!(finished.is_none());
        assert_eq!(
            state.snapshot().planner.unwrap().notifications[0].title,
            "new account"
        );
        assert_eq!(state.snapshot().planner_sync.last_applied_at, Some(at(20)));
        assert_eq!(state.snapshot().planner_sync.last_error, None);
    }
}

#[tokio::test]
async fn signed_out_refreshes_do_not_make_fetch_failed_and_logout_clears_the_status() {
    let state = shell();
    let session = state.planner_session().unwrap();
    arrived_at(&state, &session, listing("before logout"), at(1));
    state.end_session();
    state.set_session(SessionView::SignedOut);
    assert_eq!(
        refresh(&state, &state.lifetime).await,
        Err(ClientError::Cancelled)
    );
    assert_eq!(state.snapshot().planner_sync, SyncView::default());
    assert!(state.snapshot().planner.is_none());
}

#[tokio::test]
async fn replacing_a_session_releases_old_waiters_and_the_new_capture_can_finish() {
    let state = shell();
    let old = state.planner_session().unwrap();
    let pending = state.planner_request(&old, false).unwrap();
    state.begin_session();
    assert!(old.cancel.is_cancelled());
    assert!(pending.completion.has_changed().is_err());
    assert!(state.planner_request(&old, false).is_none());
    let current = state.planner_session().unwrap();
    assert_ne!(old.epoch, current.epoch);
    assert_ne!(old.cancel, current.cancel);
    assert!(!current.cancel.is_cancelled());
    let first = state.planner_request(&current, false).unwrap();
    run_refresh(
        &state,
        &current,
        first.drive.unwrap(),
        || std::future::ready(Ok(listing("current"))),
        || at(1),
    )
    .await;
    assert_eq!(*first.completion.borrow(), Some(Ok(())));
    assert!(!state.snapshot().planner_sync.refreshing);
}

#[tokio::test]
async fn a_late_write_does_not_refresh_the_replacement_account() {
    let state = shell();
    let (finish, response) = oneshot::channel::<Result<(), ClientError>>();
    let mut change = Box::pin(crate::commands::planner_change(&state, async {
        response.await.unwrap()
    }));
    assert!(futures_util::poll!(change.as_mut()).is_pending());
    let SessionView::SignedIn {
        mut account,
        mut device,
    } = state.snapshot().session
    else {
        panic!("the fixture is signed in");
    };
    account.id = "other-account".into();
    device.id = "other-device".into();
    state.end_session();
    state.set_session(SessionView::SignedIn { account, device });
    state.begin_session();
    finish.send(Ok(())).unwrap();
    let snapshot = change.await.expect("the original write already succeeded");
    assert!(snapshot.planner.is_none());
    assert_eq!(snapshot.planner_sync, SyncView::default());
}

#[tokio::test]
async fn successful_writes_stay_successful_when_the_following_refresh_fails() {
    let state = shell();
    let session = state.planner_session().unwrap();
    let first = state.planner_request(&session, false).unwrap();
    let mut change = Box::pin(crate::commands::planner_change(
        &state,
        std::future::ready(Ok::<_, ClientError>(())),
    ));
    // 一次 poll 必须已经走过写入成功并排好后续读取，不能靠等若干毫秒来假设它发生过。
    assert!(futures_util::poll!(change.as_mut()).is_pending());
    let mut calls = 0;
    run_refresh(
        &state,
        &session,
        first.drive.unwrap(),
        || {
            calls += 1;
            std::future::ready(if calls == 1 {
                Ok(listing("before"))
            } else {
                Err(ClientError::Network)
            })
        },
        || at(1),
    )
    .await;
    let snapshot = change.await.expect("the write already succeeded");
    assert_eq!(calls, 2);
    assert_eq!(
        snapshot.planner_sync.last_error,
        Some(sync::SyncError::FetchFailed)
    );
    assert!(!snapshot.planner_sync.refreshing);
}
