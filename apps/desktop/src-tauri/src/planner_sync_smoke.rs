//! 隔离开发宿主：复用真实同步命令与 WebView，不运行正式应用启动副作用。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use assemble_client::Client;
use assemble_protocol::account::Account;
use assemble_protocol::device::Device;
use assemble_store::secret::MemorySecretStore;
use serde::{Deserialize, Serialize};
use tauri::utils::config::{AppDirectoriesOverride, Csp};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::oneshot;

use crate::state::{
    AccountView, AppState, DeviceView, Notifier, SNAPSHOT_EVENT, SessionView, Settings, Snapshot,
};

/// 回调只切换示例自己创建的回环代理，不接受网络地址或账户输入。
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SmokeMode {
    Healthy,
    Failed,
    Held,
}

/// 运行参数只由开发示例在 Rust 内存中构造，不从网页或环境变量接受会话。
pub struct SmokeOptions {
    pub client: Client,
    pub account: Account,
    pub device: Device,
    pub directory: PathBuf,
    pub frontend_origin: String,
    pub control: Arc<dyn Fn(SmokeMode) + Send + Sync>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SmokeStep {
    FirstFailure,
    FirstSuccess,
    RefreshingRetained,
    FailedRetained,
    RetrySuccess,
    EnglishAndLayout,
    InitialReplyReplay,
    OldEventReplay,
    NewAccountReplyReplay,
    NewAccountEventReplay,
    Complete,
}

/// 只记录固定阶段和布尔结果，不接收 DOM 原文、令牌或文件路径。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmokeReport {
    pub passed: bool,
    pub step: SmokeStep,
    pub checks: u32,
}

struct Controller(Arc<dyn Fn(SmokeMode) + Send + Sync>);
struct ResultSlot(Arc<Mutex<Option<SmokeReport>>>);
#[derive(Default)]
struct DeliveryGate {
    armed: bool,
    release: Option<oneshot::Sender<()>>,
    captured_revision: Option<String>,
    oldest: Option<Snapshot>,
}
struct Deliveries {
    gate: Mutex<DeliveryGate>,
    capture_ready: tokio::sync::Notify,
}
struct QuietNotifier;

impl Notifier for QuietNotifier {
    fn received(&self, _: i32, _: &str, _: &str, _: bool) {}
    fn reminder(&self, _: i32, _: &str, _: &str) {}
}

#[tauri::command]
fn planner_smoke_control(mode: SmokeMode, app: tauri::AppHandle) {
    (app.state::<Controller>().0)(mode);
}

/// 先取得生产命令真正生成的快照，再只延迟这一条 IPC 的交付。
#[tauri::command]
async fn snapshot(app: tauri::AppHandle) -> Snapshot {
    let value = crate::commands::snapshot(app.clone());
    let waiting = {
        let deliveries = app.state::<Deliveries>();
        let mut gate = deliveries
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if gate.armed {
            gate.armed = false;
            gate.captured_revision = Some(value.revision.to_string());
            if gate.oldest.is_none() {
                gate.oldest = Some(value.clone());
            }
            let (release, waiting) = oneshot::channel();
            gate.release = Some(release);
            Some(waiting)
        } else {
            None
        }
    };
    if let Some(waiting) = waiting {
        app.state::<Deliveries>().capture_ready.notify_waiters();
        let _ = waiting.await;
    }
    value
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum DeliveryAction {
    ArmSnapshot,
    ReleaseSnapshot,
    ReplayOldest,
    SignOut,
    AdoptB,
}

#[tauri::command]
async fn planner_smoke_capture_status(app: tauri::AppHandle) -> String {
    let deliveries = app.state::<Deliveries>();
    loop {
        let ready = deliveries.capture_ready.notified();
        let revision = deliveries
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .captured_revision
            .clone();
        if let Some(revision) = revision {
            return revision;
        }
        ready.await;
    }
}

#[tauri::command]
fn planner_smoke_action(
    action: DeliveryAction,
    app: tauri::AppHandle,
) -> Result<Option<String>, String> {
    match action {
        DeliveryAction::ArmSnapshot => {
            let deliveries = app.state::<Deliveries>();
            let mut gate = deliveries
                .gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if gate.armed || gate.release.is_some() {
                return Err("SMOKE_CAPTURE_ALREADY_PENDING".into());
            }
            gate.armed = true;
            gate.captured_revision = None;
        }
        DeliveryAction::ReleaseSnapshot => {
            let release = app
                .state::<Deliveries>()
                .gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .release
                .take();
            release
                .ok_or("SMOKE_CAPTURE_NOT_PENDING")?
                .send(())
                .map_err(|()| "SMOKE_CAPTURE_WAITER_GONE")?;
        }
        DeliveryAction::ReplayOldest => {
            let captured = app
                .state::<Deliveries>()
                .gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .oldest
                .clone()
                .ok_or("SMOKE_CAPTURE_MISSING")?;
            app.emit(SNAPSHOT_EVENT, captured)
                .map_err(|_| "SMOKE_REPLAY_FAILED")?;
        }
        DeliveryAction::SignOut => {
            let state = app.state::<AppState>();
            state.client.set_bearer(None);
            state.end_session();
            state.set_session(SessionView::SignedOut);
        }
        DeliveryAction::AdoptB => {
            let state = app.state::<AppState>();
            state.client.set_bearer(None);
            state.end_session();
            // 这里只验证公共视图的发布/传输；B 没有凭据，也不会挂载发请求的日程卡片。
            state.set_session(SessionView::SignedIn {
                account: AccountView {
                    id: "smoke-transport-b".into(),
                    username: "transport-b".into(),
                    display_name: "Transport-only B".into(),
                    email: None,
                    avatar_url: None,
                },
                device: DeviceView {
                    id: "smoke-transport-device-b".into(),
                    name: "Transport-only B".into(),
                    platform: "macos".into(),
                    online: false,
                },
            });
            state.begin_session();
        }
    }
    if matches!(action, DeliveryAction::SignOut | DeliveryAction::AdoptB) {
        // 明确的交付屏障让前端等到该动作的最终状态，而非中途清理产生的一帧。
        let current = app.state::<AppState>().snapshot();
        let revision = current.revision.to_string();
        app.emit(SNAPSHOT_EVENT, current)
            .map_err(|_| "SMOKE_FENCE_FAILED")?;
        return Ok(Some(revision));
    }
    Ok(None)
}

#[tauri::command]
fn planner_smoke_complete(report: SmokeReport, app: tauri::AppHandle) {
    let success =
        report.passed && matches!(report.step, SmokeStep::Complete) && report.checks == 10;
    *app.state::<ResultSlot>()
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(report);
    app.exit(i32::from(!success));
}

fn loopback_origin(value: &str) -> Result<tauri::Url, Box<dyn std::error::Error>> {
    let url = tauri::Url::parse(value)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("SMOKE_LOOPBACK_REQUIRED".into());
    }
    Ok(url)
}

/// 只能由独立 debug 示例调用；生产构建不包含此模块或任何对应命令。
pub fn run(options: SmokeOptions) -> Result<SmokeReport, Box<dyn std::error::Error>> {
    let _ = loopback_origin(options.client.origin().as_str())?;
    let frontend = loopback_origin(&options.frontend_origin)?;
    let directory = options.directory.canonicalize()?;
    if !directory.starts_with(std::env::temp_dir().canonicalize()?) {
        return Err("SMOKE_TEMP_DIRECTORY_REQUIRED".into());
    }
    let mut context = crate::context();
    context.config_mut().identifier = "com.puzzlefuzzy.assemble.plannersmoke".into();
    context.config_mut().app.app_directories_override =
        Some(AppDirectoriesOverride::Root(directory.join("app")));
    context.config_mut().build.dev_url = Some(frontend.clone());
    context.config_mut().app.security.dev_csp = Some(Csp::Policy(format!(
        "default-src 'self'; connect-src ipc: http://ipc.localhost {frontend} ws://127.0.0.1:{}; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data:",
        frontend.port().ok_or("SMOKE_PORT_REQUIRED")?
    )));
    let result = Arc::new(Mutex::new(None));
    let result_for_app = Arc::clone(&result);
    let control = options.control;
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            snapshot,
            crate::commands::planner_refresh,
            planner_smoke_control,
            planner_smoke_action,
            planner_smoke_capture_status,
            planner_smoke_complete,
        ])
        .setup(move |app| {
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let downloads = directory.join("Downloads");
            std::fs::create_dir_all(&downloads)?;
            let state = AppState::new(
                app.handle().clone(),
                options.client,
                Some(Arc::new(MemorySecretStore::new())),
                Settings {
                    planner_muted: true,
                    receive_directory: Some(downloads.clone()),
                    ..Settings::default()
                },
                downloads,
                Arc::new(QuietNotifier),
            );
            app.manage(state);
            app.manage(Controller(control));
            app.manage(Deliveries {
                gate: Mutex::new(DeliveryGate::default()),
                capture_ready: tokio::sync::Notify::new(),
            });
            app.manage(ResultSlot(result_for_app));
            app.state::<AppState>().set_session(SessionView::SignedIn {
                account: AccountView::from(&options.account),
                device: DeviceView::from(&options.device),
            });
            app.state::<AppState>().begin_session();
            WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("planner-sync-smoke.html".into()),
            )
            .title("Assemble 隔离同步验收")
            .inner_size(760.0, 900.0)
            .visible(false)
            .build()?;
            let timeout = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(45)).await;
                timeout.exit(2);
            });
            Ok(())
        })
        .build(context)?;
    // 示例要在事件循环结束后显式停止本地服务，不能用直接结束进程的 run。
    let exit_code = app.run_return(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            app.state::<AppState>().lifetime.cancel();
        }
    });
    let report = result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let report = report.ok_or("SMOKE_UI_DID_NOT_COMPLETE")?;
    if report.passed
        && (exit_code != 0 || !matches!(report.step, SmokeStep::Complete) || report.checks != 10)
    {
        return Err("SMOKE_REPORT_INVALID".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::loopback_origin;

    #[test]
    fn smoke_host_rejects_remote_origins_and_non_origin_urls() {
        assert!(loopback_origin("http://127.0.0.1:1421").is_ok());
        for value in [
            "https://as.yxswy.com",
            "http://localhost:1421",
            "http://127.0.0.1",
            "http://user:password@127.0.0.1:1421",
            "http://127.0.0.1:1421/path",
            "http://127.0.0.1:1421/?origin=production",
        ] {
            assert!(loopback_origin(value).is_err());
        }
    }
}
