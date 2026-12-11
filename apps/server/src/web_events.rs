//! 网页只接收失效通知。匿名流仅订阅公开影视，网页会话从不被当成设备身份。
use std::sync::Arc;

use assemble_protocol::content::ContentResource;
use assemble_protocol::events::{EVENT_HEARTBEAT, Event};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use futures_util::StreamExt;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::{auth, error::ApiError, events::Message, http::Shared};

#[derive(Default, serde::Deserialize)]
pub struct Options {
    #[serde(default)]
    admin: bool,
}

pub async fn stream(
    State(state): State<Shared>,
    Query(options): Query<Options>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // 同站子域也可能承载静态上传内容，不能把 same-site 当成本站。
    if headers
        .get("sec-fetch-site")
        .is_some_and(|value| value != "same-origin" && value != "none")
        || headers
            .get(header::ORIGIN)
            .is_some_and(|value| value != state.config.public_origin.as_str())
        || headers.contains_key(header::AUTHORIZATION)
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "the change stream requires the first-party browser origin",
        ));
    }
    let session = auth::web_session(&state.pool, &CookieJar::from_headers(&headers)).await;
    if options.admin {
        let allowed = match &session {
            Some(session) => sqlx::query_scalar::<_, bool>("SELECT is_super_admin = 1 AND email_verified_at IS NOT NULL AND suspended_at IS NULL FROM accounts WHERE id = ?")
                .bind(&session.account_id).fetch_optional(&state.pool).await?.unwrap_or(false),
            None => false,
        };
        if !allowed {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "administrator access is required",
            ));
        }
    }
    let receiver = session
        .as_ref()
        .map(|session| state.hub.subscribe(&session.account_id));
    let shared = state.hub.subscribe_shared();
    let (sender, outgoing) = mpsc::channel(16);
    let admin = options.admin.then(|| state.hub.subscribe_admin());
    tokio::spawn(follow(state, session, receiver, shared, admin, sender));
    let body = ReceiverStream::new(outgoing).map(Ok::<_, std::convert::Infallible>);
    let mut response = Sse::new(body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

async fn receive(
    receiver: &mut Option<broadcast::Receiver<Arc<Message>>>,
) -> Result<Arc<Message>, broadcast::error::RecvError> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

async fn follow(
    state: Shared,
    session: Option<auth::WebSession>,
    mut receiver: Option<broadcast::Receiver<Arc<Message>>>,
    mut shared: broadcast::Receiver<ContentResource>,
    mut admin: Option<broadcast::Receiver<ContentResource>>,
    sender: mpsc::Sender<SseEvent>,
) {
    // 先订阅再通知 ready；客户端随后读取名单，订阅建立期间的变化也不会漏掉。
    let ready =
        serde_json::json!({"accountId": session.as_ref().map(|session| &session.account_id)})
            .to_string();
    if sender
        .send(SseEvent::default().event("ready").data(ready))
        .await
        .is_err()
    {
        return;
    }
    let closing = state.hub.closing_token();
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + EVENT_HEARTBEAT,
        EVENT_HEARTBEAT,
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = sender.closed() => break,
            () = closing.cancelled() => break,
            changed = shared.recv() => {
                let Ok(resource) = changed else { break; };
                if !emit(&sender, Event::ContentChanged { resource }).await { break; }
            }
            changed = receive_admin(&mut admin) => {
                let Ok(resource) = changed else { break; };
                if !emit(&sender, Event::ContentChanged { resource }).await { break; }
            }
            changed = receive(&mut receiver) => {
                let Ok(changed) = changed else { break; };
                let resource = match changed.as_ref() {
                    Message::AccountSuspended => {
                        let _ = sender.send(SseEvent::default().event("auth_changed").data("{}")).await;
                        break;
                    }
                    Message::DevicesChanged => Some(ContentResource::Devices),
                    Message::Event { event, .. } => match event.as_ref() {
                        Event::ContentChanged { resource } => Some(*resource),
                        Event::PlannerChanged { .. } => Some(ContentResource::Planner),
                        _ => None,
                    },
                };
                if let Some(resource) = resource
                    && !emit(&sender, Event::ContentChanged { resource }).await { break; }
            }
            _ = heartbeat.tick() => {
                if let Some(session) = &session {
                    let valid: Result<bool, _> = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM web_sessions s JOIN accounts a ON a.id=s.account_id WHERE s.id=? AND s.account_id=? AND s.expires_at>? AND a.suspended_at IS NULL AND (? = 0 OR (a.is_super_admin = 1 AND a.email_verified_at IS NOT NULL)))")
                        .bind(&session.id).bind(&session.account_id).bind(assemble_protocol::primitives::Timestamp::now().as_millis()).bind(admin.is_some()).fetch_one(&state.pool).await;
                    if !matches!(valid, Ok(true)) {
                        let _ = sender.send(SseEvent::default().event("auth_changed").data("{}")).await;
                        break;
                    }
                }
                if sender.send(SseEvent::default().comment("ping")).await.is_err() { break; }
            }
        }
    }
}

async fn receive_admin(
    receiver: &mut Option<broadcast::Receiver<ContentResource>>,
) -> Result<ContentResource, broadcast::error::RecvError> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

// 网页使用具名事件；设备流保留原有 data 帧格式，兼容已安装客户端。
async fn emit(sender: &mpsc::Sender<SseEvent>, event: Event) -> bool {
    let Ok(payload) = serde_json::to_string(&event) else {
        return false;
    };
    sender
        .send(SseEvent::default().event(event.kind()).data(payload))
        .await
        .is_ok()
}
