//! 第一方免登录下载页；访客 Cookie 与账户网页会话完全独立。
use std::path::Path as Directory;

use assemble_download::DownloadError;
use assemble_download::web::{SESSION_SECONDS, Session};
use assemble_protocol::downloads::{DownloadInput, DownloadPreview};
use assemble_protocol::web_downloads::{Start, Started, View};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

use crate::error::ApiError;
use crate::http::{Shared, read_json};

const COOKIE: &str = "assemble.web-downloads";

pub fn routes(directory: &Directory) -> Router<Shared> {
    Router::new()
        .route("/v1/web-downloads/session", post(create))
        .route("/v1/web-downloads", get(view))
        .route("/v1/web-downloads/events", get(events))
        .route("/v1/web-downloads/prepare", post(prepare))
        .route("/v1/web-downloads/tasks", post(start))
        .route("/v1/web-downloads/tasks/{id}/{action}", post(action))
        .route("/v1/web-downloads/tasks/{id}/files/{file}", get(content))
        .route(
            "/downloads",
            get(|| async { Redirect::permanent("/downloads/") }),
        )
        .nest_service("/downloads/", ServeDir::new(directory))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn(response_headers))
}

fn guard(
    state: &Shared,
    headers: &HeaderMap,
    mutation: bool,
    attachment: bool,
) -> Result<(), ApiError> {
    let expected = state.config.public_origin.as_str().trim_end_matches('/');
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if (!attachment
        && headers
            .get("x-assemble-web-downloads")
            .and_then(|value| value.to_str().ok())
            != Some("1"))
        || origin.is_some_and(|origin| origin != expected)
        || (mutation && origin != Some(expected))
        || headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|site| site != "same-origin" && site != "none")
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "WEB_DOWNLOAD_FORBIDDEN",
            "request source is forbidden",
        ));
    }
    Ok(())
}

async fn session(state: &Shared, jar: &CookieJar) -> Result<Arc<Session>, ApiError> {
    let token = jar
        .get(COOKIE)
        .ok_or_else(|| error(DownloadError::Expired))?;
    state
        .web_downloads
        .session(token.value())
        .await
        .map_err(error)
}

async fn create(
    State(state): State<Shared>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<(CookieJar, Json<View>), ApiError> {
    guard(&state, &headers, true, false)?;
    if let Ok(session) = session(&state, &jar).await {
        return Ok((jar, Json(session.view().await.map_err(error)?)));
    }
    let grant = state.web_downloads.create().await.map_err(error)?;
    let cookie = Cookie::build((COOKIE, grant.credential.expose().to_owned()))
        .path("/v1/web-downloads")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(state.config.public_origin.as_str().starts_with("https://"))
        .max_age(time::Duration::seconds(SESSION_SECONDS))
        .build();
    Ok((
        jar.add(cookie),
        Json(grant.session.view().await.map_err(error)?),
    ))
}

async fn view(
    State(state): State<Shared>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<Json<View>, ApiError> {
    guard(&state, &headers, false, false)?;
    Ok(Json(
        session(&state, &jar).await?.view().await.map_err(error)?,
    ))
}

async fn events(
    State(state): State<Shared>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<Response, ApiError> {
    guard(&state, &headers, false, true)?;
    let session = session(&state, &jar).await?;
    let changes = session.changes();
    let stream = futures_util::stream::unfold(
        (session, changes, 0_u8),
        |(session, mut changes, phase)| async move {
            if phase == 2 || session.is_closed() {
                return None;
            }
            if phase == 1 {
                let remaining =
                    u64::try_from(session.expires_at().as_millis().saturating_sub(
                        assemble_protocol::primitives::Timestamp::now().as_millis(),
                    ))
                    .unwrap_or(0);
                tokio::select! {
                    result = changes.changed() => { if result.is_err() { return None; } },
                    () = tokio::time::sleep(std::time::Duration::from_millis(remaining)) => {},
                }
            }
            if session.is_closed() {
                return None;
            }
            changes.borrow_and_update();
            let (event, next) = match session.view().await {
                Ok(view) => (
                    axum::response::sse::Event::default()
                        .event("snapshot")
                        .json_data(view)
                        .ok()?,
                    1,
                ),
                Err(_) => (
                    axum::response::sse::Event::default()
                        .event("expired")
                        .data("expired"),
                    2,
                ),
            };
            Some((
                Ok::<_, std::convert::Infallible>(event),
                (session, changes, next),
            ))
        },
    );
    Ok(axum::response::Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::default())
        .into_response())
}

async fn prepare(
    State(state): State<Shared>,
    jar: CookieJar,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<DownloadPreview>, ApiError> {
    guard(&state, &headers, true, false)?;
    let session = session(&state, &jar).await?;
    let input: DownloadInput = read_json(&body)?;
    Ok(Json(
        state
            .web_downloads
            .prepare(&session, input)
            .await
            .map_err(error)?,
    ))
}

async fn start(
    State(state): State<Shared>,
    jar: CookieJar,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Started>, ApiError> {
    guard(&state, &headers, true, false)?;
    let session = session(&state, &jar).await?;
    let input: Start = read_json(&body)?;
    Ok(Json(Started {
        id: session.start(input).await.map_err(error)?,
    }))
}

async fn action(
    State(state): State<Shared>,
    Path((id, action)): Path<(String, String)>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<Json<View>, ApiError> {
    guard(&state, &headers, true, false)?;
    let session = session(&state, &jar).await?;
    session.action(&id, &action).await.map_err(error)?;
    Ok(Json(session.view().await.map_err(error)?))
}

async fn content(
    State(state): State<Shared>,
    Path((id, file_id)): Path<(String, u32)>,
    jar: CookieJar,
    request: Request,
) -> Result<Response, ApiError> {
    guard(&state, request.headers(), false, true)?;
    let file = session(&state, &jar)
        .await?
        .file(&id, file_id)
        .await
        .map_err(error)?;
    let filename = file.file.name.rsplit('/').next().unwrap_or("download");
    let disposition = format!(
        "attachment; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(filename, percent_encoding::NON_ALPHANUMERIC)
    );
    let mut response = ServeFile::new(file.path)
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {})
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(|_| error(DownloadError::Storage))?,
    );
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    Ok(response)
}

fn error(failure: DownloadError) -> ApiError {
    let status = match failure {
        DownloadError::Expired | DownloadError::AccountMismatch => StatusCode::GONE,
        DownloadError::InvalidSource | DownloadError::Unsupported | DownloadError::Limit => {
            StatusCode::BAD_REQUEST
        }
        DownloadError::Busy => StatusCode::TOO_MANY_REQUESTS,
        DownloadError::NoSpace | DownloadError::ServerQuota => StatusCode::INSUFFICIENT_STORAGE,
        DownloadError::Storage | DownloadError::ToolsUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, failure.code(), failure.to_string())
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
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'none'; form-action 'self'"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use serde_json::{Value, json};

    const ORIGIN: &str = "http://127.0.0.1:8787";

    fn request(method: &str, path: &str, cookie: Option<&str>, body: Value) -> Request {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("x-assemble-web-downloads", "1")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        request.body(Body::from(body.to_string())).unwrap()
    }

    async fn fixture() -> (tempfile::TempDir, Shared, Router) {
        let dir = tempfile::tempdir().unwrap();
        let mut config = crate::Config::development(dir.path());
        config.downloads_web_assets_dir = dir.path().join("site");
        std::fs::create_dir(&config.downloads_web_assets_dir).unwrap();
        std::fs::write(
            config.downloads_web_assets_dir.join("index.html"),
            b"public downloads",
        )
        .unwrap();
        let pool = crate::db::open(dir.path()).await.unwrap();
        let mut state = crate::http::AppState::new(pool, config);
        state.web_downloads =
            assemble_download::web::Runtime::for_test(dir.path().join("web-downloads"));
        let state = Arc::new(state);
        let router = routes(&state.config.downloads_web_assets_dir).with_state(Arc::clone(&state));
        (dir, state, router)
    }

    #[tokio::test]
    async fn anonymous_page_and_http_only_browser_session_do_not_create_accounts() {
        let (_dir, state, router) = fixture().await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/downloads/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = router
            .clone()
            .oneshot(request(
                "POST",
                "/v1/web-downloads/session",
                None,
                json!({}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Strict"));
        assert!(cookie.contains("Path=/v1/web-downloads"));
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap();
        assert!(body["tasks"].as_array().unwrap().is_empty());
        assert!(body.get("credential").is_none());
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                "/v1/web-downloads",
                Some(&cookie),
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = router
            .oneshot(request(
                "GET",
                "/v1/web-downloads",
                Some("assemble.session=not-a-guest"),
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::GONE);
        let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM accounts")
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert_eq!(accounts, 0);
        state.web_downloads.shutdown().await;
        state.pool.close().await;
    }

    #[tokio::test]
    async fn mutations_need_same_origin_and_never_accept_a_private_source_or_unknown_credential_fields()
     {
        let (_dir, state, router) = fixture().await;
        for invalid in ["origin", "x-assemble-web-downloads", "sec-fetch-site"] {
            let mut input = request("POST", "/v1/web-downloads/session", None, json!({}));
            if invalid == "sec-fetch-site" {
                input
                    .headers_mut()
                    .insert(invalid, HeaderValue::from_static("cross-site"));
            } else {
                input.headers_mut().remove(invalid);
            }
            let response = router.clone().oneshot(input).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let grant = state.web_downloads.create().await.unwrap();
        let cookie = format!("{COOKIE}={}", grant.credential.expose());
        for input in [
            json!({"kind":"hls","url":"http://127.0.0.1/private"}),
            json!({"kind":"hls","url":"https://example.test/public","cookie":"not-allowed"}),
        ] {
            let response = router
                .clone()
                .oneshot(request(
                    "POST",
                    "/v1/web-downloads/prepare",
                    Some(&cookie),
                    input,
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        let response = router
            .oneshot(request(
                "GET",
                &format!("/v1/web-downloads/tasks/{}/files/0", "f".repeat(32)),
                Some(&cookie),
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::GONE);
        state.web_downloads.shutdown().await;
        state.pool.close().await;
    }
}
