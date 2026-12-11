//! 匿名网页快传的 HTTP 适配；账户 Cookie 和设备令牌不能替代短期会话授权。

use std::path::Path as Directory;
use std::time::{Duration, Instant};

use assemble_protocol::quick_transfer::{
    Batch, InvitationProof, NetworkConfig, Poll, Role, Session,
};
use assemble_quick_transfer::{Error, Lease};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use serde::Deserialize;
use tower_http::services::ServeDir;

use crate::error::ApiError;
use crate::http::{Shared, read_json};
use crate::source::Source;

pub fn routes(directory: &Directory) -> Router<Shared> {
    let api = Router::new()
        .route("/v1/quick/config", get(network_config))
        .route("/v1/quick/rooms", post(create))
        .route("/v1/quick/rooms/{id}/join", post(join))
        .route("/v1/quick/rooms/{id}/peers/{role}/messages", post(send))
        .route("/v1/quick/rooms/{id}/peers/{role}", get(poll).delete(close))
        .layer(DefaultBodyLimit::max(600 * 1024));
    Router::new()
        .merge(api)
        .route("/quick", get(|| async { Redirect::permanent("/quick/") }))
        .nest_service("/quick/", ServeDir::new(directory))
        .layer(middleware::from_fn(response_headers))
}

fn guard(state: &Shared, headers: &HeaderMap, mutation: bool) -> Result<(), ApiError> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let expected = state.config.public_origin.as_str().trim_end_matches('/');
    if headers
        .get("x-assemble-quick")
        .and_then(|value| value.to_str().ok())
        != Some("1")
        || origin.is_some_and(|value| value != expected)
        || (mutation && origin != Some(expected))
        || headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|site| site != "same-origin" && site != "none")
    {
        return Err(error(Error::Forbidden));
    }
    Ok(())
}

async fn network_config(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<NetworkConfig>, ApiError> {
    guard(&state, &headers, false)?;
    Ok(Json(NetworkConfig {
        stun_urls: state.config.quick_stun_urls.clone(),
    }))
}

fn cookie_name(role: Role) -> String {
    format!("assemble.quick.{}", role.name())
}

fn token(jar: &CookieJar, role: Role) -> Result<&str, ApiError> {
    jar.get(&cookie_name(role))
        .map(Cookie::value)
        .ok_or_else(|| error(Error::Forbidden))
}

fn session_cookie(state: &Shared, id: &str, role: Role, credential: &str) -> Cookie<'static> {
    let secure = state.config.public_origin.as_str().starts_with("https://");
    Cookie::build((cookie_name(role), credential.to_owned()))
        .path(format!("/v1/quick/rooms/{id}"))
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Strict)
        // 心跳续期，避免大量已结束房间的 Cookie 挤占同源的账户会话。
        .max_age(time::Duration::minutes(2))
        .build()
}

fn lease_response(state: &Shared, jar: CookieJar, lease: Lease) -> (CookieJar, Json<Session>) {
    let cookie = session_cookie(
        state,
        &lease.session.room_id,
        lease.session.role,
        lease.credential.expose(),
    );
    (jar.add(cookie), Json(lease.session))
}

async fn create(
    State(state): State<Shared>,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    guard(&state, &headers, true)?;
    let input: InvitationProof = read_json(&body)?;
    let source = Source::read(&headers, state.config.client_ip_header.as_ref());
    let lease = state
        .quick_transfer
        .create(&input.proof, source.key(), Instant::now())
        .map_err(error)?;
    Ok(lease_response(&state, jar, lease))
}

async fn join(
    State(state): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    guard(&state, &headers, true)?;
    let input: InvitationProof = read_json(&body)?;
    let source = Source::read(&headers, state.config.client_ip_header.as_ref());
    let lease = state
        .quick_transfer
        .join(&id, &input.proof, source.key(), Instant::now())
        .map_err(error)?;
    Ok(lease_response(&state, jar, lease))
}

async fn send(
    State(state): State<Shared>,
    Path((id, role)): Path<(String, Role)>,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    guard(&state, &headers, true)?;
    let input: Batch = read_json(&body)?;
    state
        .quick_transfer
        .post(&id, role, token(&jar, role)?, &input, Instant::now())
        .map_err(error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Cursor {
    #[serde(default)]
    after: u64,
    #[serde(default)]
    paired: bool,
}

async fn poll(
    State(state): State<Shared>,
    Path((id, role)): Path<(String, Role)>,
    Query(cursor): Query<Cursor>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<(CookieJar, Json<Poll>), ApiError> {
    guard(&state, &headers, false)?;
    let token = token(&jar, role)?.to_owned();
    let subscription = state
        .quick_transfer
        .watch(&id, role, &token, Instant::now())
        .map_err(error)?;
    let notified = subscription.wake.notified();
    tokio::pin!(notified);
    // 注册等待必须早于读信箱，避免读取与订阅之间漏掉一批内容。
    notified.as_mut().enable();
    let current = state
        .quick_transfer
        .poll(&id, role, &token, cursor.after, Instant::now())
        .map_err(error)?;
    if !current.frames.is_empty() || current.paired != cursor.paired {
        return Ok((
            jar.add(session_cookie(&state, &id, role, &token)),
            Json(current),
        ));
    }
    let _ = tokio::time::timeout(Duration::from_secs(20), notified).await;
    Ok((
        jar.add(session_cookie(&state, &id, role, &token)),
        Json(
            state
                .quick_transfer
                .poll(&id, role, &token, cursor.after, Instant::now())
                .map_err(error)?,
        ),
    ))
}

async fn close(
    State(state): State<Shared>,
    Path((id, role)): Path<(String, Role)>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    guard(&state, &headers, true)?;
    let closed = state
        .quick_transfer
        .close(&id, role, token(&jar, role)?, Instant::now());
    if let Err(reason) = closed
        && reason != Error::Expired
    {
        return Err(error(reason));
    }
    let cookie = Cookie::build((cookie_name(role), ""))
        .path(format!("/v1/quick/rooms/{id}"))
        .build();
    Ok((jar.remove(cookie), StatusCode::NO_CONTENT))
}

fn error(error: Error) -> ApiError {
    let (status, code) = match error {
        Error::Invalid => (StatusCode::BAD_REQUEST, "QUICK_INVALID"),
        Error::Forbidden => (StatusCode::FORBIDDEN, "QUICK_FORBIDDEN"),
        Error::Expired => (StatusCode::GONE, "QUICK_EXPIRED"),
        Error::Claimed => (StatusCode::CONFLICT, "QUICK_CLAIMED"),
        Error::Conflict => (StatusCode::CONFLICT, "QUICK_CONFLICT"),
        Error::NotReady => (StatusCode::CONFLICT, "QUICK_NOT_READY"),
        Error::Backpressure => (StatusCode::TOO_MANY_REQUESTS, "QUICK_BACKPRESSURE"),
        Error::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "QUICK_RATE_LIMITED"),
        Error::Capacity | Error::Unavailable => {
            (StatusCode::SERVICE_UNAVAILABLE, "QUICK_UNAVAILABLE")
        }
    };
    ApiError::new(status, code, error.to_string())
}

async fn response_headers(request: Request, next: Next) -> Response {
    if request.method() == Method::OPTIONS {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'none'; form-action 'self'"
    ));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn https_session_cookie_is_secure_short_lived_and_room_scoped() {
        let directory = tempfile::tempdir().unwrap();
        let config = crate::Config::development(directory.path()).with_public_origin(
            assemble_protocol::origin::ServerOrigin::parse("https://quick.example").unwrap(),
        );
        let pool = crate::db::open(directory.path()).await.unwrap();
        let state = Arc::new(crate::http::AppState::new(pool.clone(), config));
        let cookie = session_cookie(&state, "example-room", Role::Sender, "test-only-credential");
        assert_eq!(cookie.secure(), Some(true));
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.same_site(), Some(SameSite::Strict));
        assert_eq!(cookie.path(), Some("/v1/quick/rooms/example-room"));
        assert_eq!(cookie.max_age(), Some(time::Duration::minutes(2)));
        pool.close().await;
    }
}
