//! 文件夹共享只存在于当前进程；每个根目录有独立端口，退出前显式停止。
#![cfg_attr(test, allow(clippy::pedantic))]

mod content;
mod network;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 只向界面交付目录名称和地址，不交付可反传的文件系统路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceView {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub urls: Vec<String>,
    pub started_at: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the selected folder is unavailable")]
    InvalidFolder,
    #[error("the local static service was not found")]
    NotFound,
    #[error("the local static service could not start")]
    StartFailed,
    #[error("the local static service manager has stopped")]
    Stopped,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidFolder => "LOCAL_SITES_INVALID_FOLDER",
            Self::NotFound => "LOCAL_SITES_NOT_FOUND",
            Self::StartFailed => "LOCAL_SITES_START_FAILED",
            Self::Stopped => "LOCAL_SITES_FAILED",
        }
    }
}

struct Service {
    root: PathBuf,
    view: ServiceView,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    services: BTreeMap<String, Service>,
    sequence: u64,
    stopped: bool,
}

/// 多个目录共用一个管理器，锁内只做开关操作，不处理 HTTP 内容。
#[derive(Clone, Default)]
pub struct LocalSites {
    state: Arc<Mutex<State>>,
}

impl LocalSites {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start(&self, root: PathBuf) -> Result<ServiceView, Error> {
        let (root, directory, addresses) = tokio::task::spawn_blocking(move || {
            let root = root.canonicalize().map_err(|_| Error::InvalidFolder)?;
            let directory = Dir::open_ambient_dir(&root, cap_std::ambient_authority())
                .map_err(|_| Error::InvalidFolder)?;
            Ok::<_, Error>((root, Arc::new(directory), network::addresses()))
        })
        .await
        .map_err(|_| Error::InvalidFolder)??;

        // 同一目录的并发右键请求串行判重；只比较完全相同的根，父子目录分别管理。
        let mut state = self.state.lock().await;
        if state.stopped {
            return Err(Error::Stopped);
        }
        state
            .services
            .retain(|_, service| !service.task.is_finished());
        if let Some(existing) = state.services.values().find(|service| service.root == root) {
            let mut view = existing.view.clone();
            view.urls = network::urls(&addresses, view.port);
            return Ok(view);
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))
            .await
            .map_err(|_| Error::StartFailed)?;
        let port = listener
            .local_addr()
            .map_err(|_| Error::StartFailed)?
            .port();
        state.sequence = state.sequence.checked_add(1).ok_or(Error::StartFailed)?;
        let view = ServiceView {
            id: format!("local-site-{}", state.sequence),
            name: root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Shared folder")
                .to_owned(),
            port,
            urls: network::urls(&addresses, port),
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        let stop = CancellationToken::new();
        let task = tokio::spawn(network::serve(listener, directory, stop.clone(), port));
        state.services.insert(
            view.id.clone(),
            Service {
                root,
                view: view.clone(),
                stop,
                task,
            },
        );
        Ok(view)
    }

    pub async fn list(&self) -> Vec<ServiceView> {
        let mut views: Vec<_> = {
            let mut state = self.state.lock().await;
            state
                .services
                .retain(|_, service| !service.task.is_finished());
            state
                .services
                .values()
                .map(|service| service.view.clone())
                .collect()
        };
        // 切换网卡或 DHCP 后按当前地址展示，不在服务状态锁里执行接口枚举。
        let addresses = tokio::task::spawn_blocking(network::addresses)
            .await
            .unwrap_or_else(|_| vec![std::net::Ipv4Addr::LOCALHOST]);
        for view in &mut views {
            view.urls = network::urls(&addresses, view.port);
        }
        views.sort_by(|left, right| right.started_at.cmp(&left.started_at));
        views
    }

    pub async fn stop(&self, id: &str) -> Result<(), Error> {
        let service = self
            .state
            .lock()
            .await
            .services
            .remove(id)
            .ok_or(Error::NotFound)?;
        finish(service).await;
        Ok(())
    }

    pub async fn shutdown(&self) {
        let services = {
            let mut state = self.state.lock().await;
            state.stopped = true;
            std::mem::take(&mut state.services)
        };
        // 先同时发出取消，后逐个等待，避免服务个数放大退出等待时间。
        for service in services.values() {
            service.stop.cancel();
        }
        for service in services.into_values() {
            finish(service).await;
        }
    }
}

async fn finish(mut service: Service) {
    service.stop.cancel();
    // listener 和连接都归同一个任务所有；兜底 abort 会触发 JoinSet 的连接清理。
    if tokio::time::timeout(Duration::from_secs(2), &mut service.task)
        .await
        .is_err()
    {
        service.task.abort();
        let _ = service.task.await;
    }
}
