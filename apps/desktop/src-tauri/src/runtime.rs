//! 登录之后常驻的后台任务。
//!
//! 三个循环，都随应用退出结束：
//!
//! - [`watch_health`]：隔一段时间探一次服务，让界面上的"是否可达"不过期；
//! - [`follow_events`]：登录期间维持一条事件流，把设备列表与待接收的文件同步到状态里。
//!   流断了由客户端自动重连；登录失效时收摊，并请用户重新登录；
//! - [`transfers::run`]：把别的设备发来的文件一个一个收到本机，把排队的文件发出去。
//!
//! 事件流不补送断线期间的变化，所以每次连上（收到 `hello`）都重新拉一遍设备列表、云盘名单、
//! 问一遍还有哪些文件在等我；正常连接时仅响应服务端变化，不定时重读业务数据。

use std::time::Duration;

use assemble_client::{ClientError, RequestOptions};
use assemble_protocol::device::Device;
use assemble_protocol::events::Event;
use assemble_protocol::sends::Send as SendRecord;
use futures_util::StreamExt;
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

use crate::planner;
use crate::session;
use crate::state::{AppState, DeviceView, StreamState};
use crate::transfers;

/// 探活的间隔。
const HEALTH_INTERVAL: Duration = Duration::from_secs(30);

/// 探活与拉设备列表的时限。
const SHORT_TIMEOUT: Duration = Duration::from_secs(6);

/// 启动后台循环。
pub fn start(app: &AppHandle) {
    crate::remote::start(app);
    let health = app.clone();
    tauri::async_runtime::spawn(async move { watch_health(health).await });
    let events = app.clone();
    tauri::async_runtime::spawn(async move { follow_events(events).await });
    let receiver = app.clone();
    tauri::async_runtime::spawn(async move { transfers::run(receiver).await });
    let observations = app.clone();
    tauri::async_runtime::spawn(async move { transfers::observe(observations).await });
}

/// 隔一段时间探一次服务。界面据此决定能不能发起登录。
async fn watch_health(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut ticker = tokio::time::interval(HEALTH_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let reachable = state
            .client
            .health(&RequestOptions {
                cancel: &state.lifetime,
                timeout: Some(SHORT_TIMEOUT),
            })
            .await
            .is_ok();
        state.set_reachable(reachable);
        tokio::select! {
            () = state.lifetime.cancelled() => return,
            _ = ticker.tick() => {}
        }
    }
}

/// 一条事件流上收到的东西之后该做什么。
#[derive(Debug, PartialEq)]
enum Next {
    /// 什么都不用做：流本身在维持，内容暂时用不上。
    Nothing,
    /// 连上了：标记在线状态，并重新拉一遍设备列表。
    Connected,
    /// 换上新的设备列表。
    Devices(Vec<DeviceView>),
    /// 别的设备发来了一个文件。
    Offered(SendRecord),
    /// 一次发送的状态变了。
    Updated(SendRecord),
    /// 日程有改动；没有修订号的事件内容不能用来覆盖随后读取的名单。
    PlannerChanged,
    ContentChanged(assemble_protocol::content::ContentResource),
    /// 断了，客户端正在重连。
    Reconnecting,
    /// 服务端不再认这台设备的登录。
    Rejected,
    /// 流结束了（被取消），回到"没登录"重新判断。
    Finished,
}

/// 把事件流上的一条内容翻译成该做的事。
fn handle(item: Option<Result<Event, ClientError>>, own_device: Option<&str>) -> Next {
    match item {
        Some(Ok(event)) => match event {
            // 服务端认定的自己是另一台设备时，这条流不是我们的：当没连上处理。
            Event::Hello { device_id } if own_device == Some(device_id.as_str()) => Next::Connected,
            Event::DevicesChanged { devices } => {
                Next::Devices(devices.iter().map(DeviceView::from).collect())
            }
            Event::SendOffered { send } => Next::Offered(send),
            Event::SendUpdated { send } => Next::Updated(send),
            Event::PlannerChanged { .. }
            | Event::ContentChanged {
                resource: assemble_protocol::content::ContentResource::Planner,
            } => Next::PlannerChanged,
            Event::ContentChanged { resource } => Next::ContentChanged(resource),
            // 服务端认定的自己是另一台设备时，这条流不是我们的：当没连上处理。
            Event::Hello { .. } => Next::Nothing,
        },
        Some(Err(error)) if error.is_unauthorized() => Next::Rejected,
        Some(Err(_)) => Next::Reconnecting,
        None => Next::Finished,
    }
}

/// 登录期间维持一条事件流。
async fn follow_events(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut sessions = state.session_changes();
    loop {
        if state.lifetime.is_cancelled() {
            return;
        }
        // 没登录：等到登录状态变了再说。
        if !state.client.has_bearer() {
            let still_watched = wait_session_change(&mut sessions, &state.lifetime).await;
            // 通道被关掉只可能是因为应用在退出。
            if !still_watched {
                return;
            }
            continue;
        }
        // 这一次登录的更替到此为止已经看过了；不然下面会把它当成"又登录了一次"。
        sessions.borrow_and_update();

        let Some(planner_session) = state.planner_session() else {
            // 恢复凭据之后还要等 /me 与采用会话；此时有 bearer 不代表有可用的本机所属。
            if !wait_session_change(&mut sessions, &state.lifetime).await {
                return;
            }
            continue;
        };
        let cancel = planner_session.cancel.clone();
        let own_device = Some(planner_session.device_id.clone());
        state.set_stream(StreamState::Connecting);
        let mut stream = state.client.clone().events(cancel.child_token());
        let mut reconciliation = cancel.child_token();
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                // 重新登录了：这条流属于上一次登录，丢掉它回到外层。
                _ = sessions.changed() => break,
                item = stream.next() => match handle(item, own_device.as_deref()) {
                    Next::Nothing => {}
                    Next::Connected => {
                        state.set_stream(StreamState::Connected);
                        state.content_changed(&assemble_protocol::content::ContentResource::ALL);
                        reconciliation.cancel();
                        reconciliation = cancel.child_token();
                        reconcile(app.clone(), reconciliation.clone());
                    }
                    Next::Devices(devices) => state.set_devices(devices),
                    Next::PlannerChanged => {
                        state.content_changed(&[assemble_protocol::content::ContentResource::Planner]);
                        planner::invalidated(&state, &planner_session);
                    }
                    Next::ContentChanged(resource) => {
                        state.content_changed(&[resource]);
                        if resource == assemble_protocol::content::ContentResource::Drive { transfers::refresh_drive(&state).await; }
                    }
                    Next::Offered(send) => state.offer(&send),
                    Next::Updated(send) => {
                        // 本机已经放弃了这次发送，文件却到了服务端：去撤回，别让对面收到。
                        if state.updated(&send) {
                            let app = state.app().clone();
                            let send_id = send.id.clone();
                            tauri::async_runtime::spawn(async move {
                                let state = app.state::<AppState>();
                                transfers::withdraw(&state, &send_id, &state.lifetime).await;
                            });
                        }
                    }
                    Next::Reconnecting => {
                        reconciliation.cancel();
                        state.set_stream(StreamState::Reconnecting);
                    }
                    // 流自己断了：登录失效，或者被取消。哪一种都由下面来分辨。
                    Next::Rejected | Next::Finished => break,
                },
            }
        }
        // 丢掉流：连接随之断开，服务端会把这台设备记成离线。
        drop(stream);
        reconciliation.cancel();

        // 流是自己结束的而不是被取消的：多半是登录失效。确认一下再决定。
        if !cancel.is_cancelled() {
            match pull_devices(&state, &state.lifetime).await {
                Err(error) if error.is_unauthorized() => {
                    tracing::info!("the device is no longer signed in on the server");
                    session::revoked(&state);
                }
                _ => {}
            }
        }
    }
}

async fn wait_session_change(
    sessions: &mut tokio::sync::watch::Receiver<u64>,
    lifetime: &CancellationToken,
) -> bool {
    tokio::select! {
        () = lifetime.cancelled() => false,
        result = sessions.changed() => result.is_ok(),
    }
}

/// 补读不占住事件消费；只在失败后退避，成功即结束。每次重连取消上一轮。
fn reconcile(app: AppHandle, cancel: CancellationToken) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let mut delay = Duration::from_secs(1);
        loop {
            let result = async {
                pull_devices(&state, &cancel).await?;
                transfers::resync(&state, &cancel).await?;
                planner::refresh(&state, &cancel).await?;
                transfers::refresh_drive(&state).await;
                Ok::<_, ClientError>(())
            }
            .await;
            if cancel.is_cancelled() {
                return;
            }
            match result {
                Ok(()) => return,
                Err(error) if error.is_unauthorized() => {
                    session::revoked(&state);
                    return;
                }
                Err(error) => tracing::debug!(%error, "connection reconciliation will retry"),
            }
            tokio::select! { () = cancel.cancelled() => return, () = tokio::time::sleep(delay) => {} }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    });
}

/// 拉一次账户里的设备列表。
async fn pull_devices(
    state: &AppState,
    cancel: &CancellationToken,
) -> Result<Vec<Device>, ClientError> {
    let devices = state
        .client
        .devices(&RequestOptions {
            cancel,
            timeout: Some(SHORT_TIMEOUT),
        })
        .await?;
    if cancel.is_cancelled() {
        return Err(ClientError::Cancelled);
    }
    state.set_devices(devices.iter().map(DeviceView::from));
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use assemble_protocol::primitives::{Platform, Timestamp};
    use assemble_protocol::sends::{Direction, SendState};

    use super::*;

    #[tokio::test]
    async fn credentials_without_an_adopted_owner_wait_instead_of_spinning() {
        let (sessions, mut changes) = tokio::sync::watch::channel(0);
        let lifetime = CancellationToken::new();
        let mut waiting = Box::pin(wait_session_change(&mut changes, &lifetime));
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        sessions.send_replace(1);
        assert!(waiting.await);
        lifetime.cancel();
        assert!(!wait_session_change(&mut changes, &lifetime).await);
    }

    #[test]
    fn unversioned_planner_events_are_only_invalidation_signals() {
        let planner = assemble_protocol::schedule::Planner {
            revision: assemble_protocol::agenda::Revision::ZERO,
            navigation: Vec::new(),
            schedules: Vec::new(),
            reminders: Vec::new(),
            notifications: Vec::new(),
        };
        assert_eq!(
            handle(Some(Ok(Event::PlannerChanged { planner })), Some("me")),
            Next::PlannerChanged
        );
        assert_eq!(
            handle(
                Some(Ok(Event::ContentChanged {
                    resource: assemble_protocol::content::ContentResource::Planner,
                })),
                Some("me"),
            ),
            Next::PlannerChanged
        );
        assert_eq!(
            handle(
                Some(Ok(Event::ContentChanged {
                    resource: assemble_protocol::content::ContentResource::Memos,
                })),
                Some("me"),
            ),
            Next::ContentChanged(assemble_protocol::content::ContentResource::Memos)
        );
    }

    fn device(id: &str, online: bool) -> Device {
        Device {
            id: id.into(),
            name: format!("设备 {id}"),
            platform: Platform::Macos,
            online,
            last_seen_at: None,
            created_at: Timestamp::now(),
        }
    }

    #[test]
    fn a_hello_for_this_device_means_connected_and_a_new_device_list_replaces_the_old_one() {
        assert_eq!(
            handle(
                Some(Ok(Event::Hello {
                    device_id: "me".into()
                })),
                Some("me")
            ),
            Next::Connected
        );
        // 服务端说这条流属于别的设备：不认。
        assert_eq!(
            handle(
                Some(Ok(Event::Hello {
                    device_id: "someone-else".into()
                })),
                Some("me")
            ),
            Next::Nothing
        );
        assert_eq!(
            handle(
                Some(Ok(Event::Hello {
                    device_id: "me".into()
                })),
                None
            ),
            Next::Nothing
        );

        let listed = Next::Devices(vec![DeviceView::from(&device("me", true))]);
        assert_eq!(
            handle(
                Some(Ok(Event::DevicesChanged {
                    devices: vec![device("me", true)]
                })),
                Some("me")
            ),
            listed
        );
    }

    #[test]
    fn failures_are_told_apart_by_whether_the_login_is_still_valid() {
        let rejected = ClientError::Http {
            status: 401,
            remote_code: None,
        };
        assert_eq!(handle(Some(Err(rejected)), Some("me")), Next::Rejected);
        assert_eq!(
            handle(Some(Err(ClientError::Timeout)), Some("me")),
            Next::Reconnecting
        );
        assert_eq!(
            handle(Some(Err(ClientError::Network)), Some("me")),
            Next::Reconnecting
        );
        assert_eq!(handle(None, Some("me")), Next::Finished);
    }

    fn send(state: SendState) -> SendRecord {
        SendRecord {
            id: "s1".into(),
            direction: Direction::In,
            peer_device_id: "other".into(),
            peer_device_name: "别的设备".into(),
            name: "a.txt".into(),
            size: 1,
            mime_type: None,
            sha256: "a".repeat(64),
            state,
            failure: None,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        }
    }

    #[test]
    fn events_about_files_are_handed_over_as_they_are() {
        // 别人发来一个文件、一次发送有了结局：交给状态去接，事件循环自己不改记录。
        let offered = send(SendState::Offered);
        assert_eq!(
            handle(
                Some(Ok(Event::SendOffered {
                    send: offered.clone()
                })),
                Some("me")
            ),
            Next::Offered(offered)
        );
        let cancelled = send(SendState::Cancelled);
        assert_eq!(
            handle(
                Some(Ok(Event::SendUpdated {
                    send: cancelled.clone()
                })),
                None
            ),
            Next::Updated(cancelled)
        );
    }
}
