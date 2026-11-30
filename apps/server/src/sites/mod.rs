//! 站点控制使用既有管理权限，用户上传的内容只在独立的 HTTP 监听上提供。
mod archive;
mod delivery;
mod inspection;
mod management;
pub(crate) mod upload;

use crate::{error::ApiError, http::Shared};
use assemble_protocol::origin::ServerOrigin;
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{net::SocketAddr, path::PathBuf, sync::Mutex};
use tokio_util::sync::CancellationToken;

pub(crate) use management::{device_routes, routes};

#[derive(Clone, Debug)]
pub struct Config {
    pub addr: SocketAddr,
    pub origin: ServerOrigin,
    authority: String,
    pub(crate) operator_device: Option<String>,
}

impl Config {
    pub(crate) fn new(
        addr: SocketAddr,
        origin: ServerOrigin,
        primary: &ServerOrigin,
    ) -> Result<Self, String> {
        let url = origin.join("/");
        let primary = primary.join("/");
        // Cookie 不以端口隔离。本机也应使用不同主机名，例如 localhost 与 127.0.0.1。
        if url.host() == primary.host() || url.host().is_none() {
            return Err("静态站点入口必须使用与 Assemble 不同的主机".to_owned());
        }
        if primary.scheme() == "https" && !origin.is_secure() {
            return Err("正式服务的静态站点入口必须使用 HTTPS".to_owned());
        }
        let authority = url.authority().to_owned();
        Ok(Self {
            addr,
            origin,
            authority,
            operator_device: None,
        })
    }

    fn host_matches(&self, headers: &HeaderMap) -> bool {
        let mut hosts = headers.get_all(header::HOST).iter();
        hosts.next().is_some_and(|host| {
            host.as_bytes()
                .eq_ignore_ascii_case(self.authority.as_bytes())
        }) && hosts.next().is_none()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Runtime {
    upload: tokio::sync::Mutex<()>,
    delivery: tokio::sync::RwLock<()>,
    reservation: Mutex<Option<(String, PathBuf, u64)>>,
    stop: CancellationToken,
}

impl Runtime {
    pub(crate) fn stop_uploads(&self) {
        self.stop.cancel();
    }

    pub(crate) async fn wait_for_upload(&self) {
        let _upload = self.upload.lock().await;
    }

    pub(crate) fn pending(&self, exclude: &str) -> Option<(PathBuf, u64)> {
        self.reservation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|(id, _, _)| id != exclude)
            .map(|(_, path, bytes)| (path.clone(), *bytes))
    }
}

fn check_running(stop: &CancellationToken) -> Result<(), ApiError> {
    if stop.is_cancelled() {
        return Err(upload_stopped());
    }
    Ok(())
}

fn upload_stopped() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SITE_UPLOAD_INTERRUPTED",
        "the server is stopping site uploads",
    )
}

pub(crate) async fn primary_guard(
    State(state): State<Shared>,
    request: Request,
    next: axum::middleware::Next,
) -> Response {
    if state
        .config
        .sites
        .as_ref()
        .is_some_and(|config| config.host_matches(request.headers()))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    next.run(request).await
}

pub(crate) fn content_router(state: Shared) -> Router {
    Router::new().fallback(content).with_state(state)
}

async fn content(State(state): State<Shared>, request: Request) -> Response {
    let Some(config) = &state.config.sites else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !config.host_matches(request.headers()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (parts, _) = request.into_parts();
    delivery::serve(&state, parts.method, parts.uri, &parts.headers).await
}

fn configured(state: &Shared) -> Result<&Config, ApiError> {
    state.config.sites.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SITE_DISABLED",
            "static site origin is not configured",
        )
    })
}

fn storage_root(state: &Shared) -> PathBuf {
    state.config.data_dir.join("static-sites")
}

use assemble_protocol::sites::valid_id as id_valid;

fn check_id(value: &str) -> Result<(), ApiError> {
    if id_valid(value) {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

fn new_id() -> Result<String, ApiError> {
    crate::secrets::random_id().map_err(|_| ApiError::internal("random generation failed"))
}

#[cfg(test)]
mod tests;
