//! 本次指标的隔离原生验收；界面数据为合成夹具，日志使用实际 Sink。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use assemble_client::Client;
use assemble_store::{logfile::LogFile, secret::MemorySecretStore};
use serde::{Deserialize, Serialize};
use tauri::utils::config::{AppDirectoriesOverride, Csp};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::logging::{Sink, init_logging};
use crate::state::{AppState, Notifier, Settings};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum View {
    Main,
    Send,
}

impl View {
    fn label(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Send => "send",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Startup,
    Uploading,
    Waiting,
    Verifying,
    Publishing,
    Complete,
    Legacy,
    Zero,
    Compact,
    Finished,
}

/// 只接受固定阶段与计数，不接收 DOM 正文、文件名、路径或凭据。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewReport {
    pub view: View,
    pub passed: bool,
    pub step: Step,
    pub checks: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub passed: bool,
    pub views: Vec<ViewReport>,
    pub local_log_started: bool,
}

#[derive(Default)]
struct Reports(Arc<Mutex<Vec<ViewReport>>>);
struct QuietNotifier;

impl Notifier for QuietNotifier {
    fn received(&self, _: i32, _: &str, _: &str, _: bool) {}
    fn reminder(&self, _: i32, _: &str, _: &str) {}
}

#[tauri::command]
fn transfer_smoke_compact(window: tauri::WebviewWindow) -> std::result::Result<(), &'static str> {
    let size = match window.label() {
        "main" => tauri::LogicalSize::new(720.0, 480.0),
        "send" => tauri::LogicalSize::new(380.0, 320.0),
        _ => return Err("SMOKE_WINDOW_INVALID"),
    };
    window.set_size(size).map_err(|_| "SMOKE_RESIZE_FAILED")
}

fn create_window(app: &tauri::AppHandle, view: View) -> tauri::Result<()> {
    let (width, height) = match view {
        View::Main => (960.0, 640.0),
        View::Send => (440.0, 560.0),
    };
    WebviewWindowBuilder::new(
        app,
        view.label(),
        WebviewUrl::App(format!("transfer-metrics-smoke.html?view={}", view.label()).into()),
    )
    .title("Assemble T1 合成数据验收")
    .inner_size(width, height)
    .visible(true)
    .build()?;
    Ok(())
}

#[tauri::command]
fn transfer_smoke_report(report: ViewReport, window: tauri::WebviewWindow, app: tauri::AppHandle) {
    let valid = report.view.label() == window.label()
        && window.is_visible().unwrap_or(false)
        && report.passed
        && report.step == Step::Finished
        && report.checks == 28;
    let first = {
        let reports = app.state::<Reports>();
        let mut reports = reports.0.lock().unwrap_or_else(PoisonError::into_inner);
        if reports.iter().any(|previous| previous.view == report.view) {
            app.exit(1);
            return;
        }
        reports.push(report);
        reports.len() == 1
    };
    if !valid {
        app.exit(1);
    } else if first && window.label() == "main" {
        let _ = window.hide();
        if create_window(&app, View::Send).is_err() {
            app.exit(1);
        }
    } else {
        app.exit(i32::from(first));
    }
}

fn loopback(value: &str) -> Result<tauri::Url> {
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

/// 由脚本创建的系统临时目录承载所有状态，不安装应用或启动正式插件。
pub fn run(frontend: &str, server: &str, directory: PathBuf) -> Result<Report> {
    let frontend = loopback(frontend)?;
    let _ = loopback(server)?;
    let directory = directory.canonicalize()?;
    if !directory.starts_with(std::env::temp_dir().canonicalize()?) {
        return Err("SMOKE_TEMP_DIRECTORY_REQUIRED".into());
    }
    let sink = Sink::default();
    init_logging(sink.clone());
    let blocked = directory.join("blocked-log-directory");
    std::fs::write(&blocked, b"synthetic non-directory")?;
    sink.attach(LogFile::open(&blocked, "desktop.log"));
    let logs = directory.join("logs");
    sink.attach(LogFile::open(&logs, "desktop.log"));
    tracing::info!("transfer metrics isolated native smoke started");
    let client = Client::new(assemble_protocol::origin::ServerOrigin::parse(server)?)?;
    let mut context = crate::context();
    context.config_mut().identifier = "com.puzzlefuzzy.assemble.transfermetricsmoke".into();
    context.config_mut().app.app_directories_override =
        Some(AppDirectoriesOverride::Root(directory.join("app")));
    context.config_mut().build.dev_url = Some(frontend.clone());
    context.config_mut().app.security.dev_csp = Some(Csp::Policy(format!(
        "default-src 'self'; connect-src ipc: http://ipc.localhost {frontend} ws://127.0.0.1:{}; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data:",
        frontend.port().ok_or("SMOKE_PORT_REQUIRED")?
    )));
    let reports = Arc::new(Mutex::new(Vec::new()));
    let reports_for_app = Arc::clone(&reports);
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            transfer_smoke_compact,
            transfer_smoke_report
        ])
        .setup(move |app| {
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let downloads = directory.join("synthetic-received");
            std::fs::create_dir_all(&downloads)?;
            app.manage(AppState::new(
                app.handle().clone(),
                client,
                Some(Arc::new(MemorySecretStore::new())),
                Settings {
                    planner_muted: true,
                    receive_directory: Some(downloads.clone()),
                    ..Settings::default()
                },
                downloads,
                Arc::new(QuietNotifier),
            ));
            app.manage(Reports(reports_for_app));
            create_window(app.handle(), View::Main)?;
            let timeout = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(40)).await;
                timeout.exit(2);
            });
            Ok(())
        })
        .build(context)?;
    let exit = app.run_return(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            app.state::<AppState>().lifetime.cancel();
        }
    });
    let reports = reports
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let text = std::fs::read_to_string(logs.join("desktop.log"))?;
    let local_log_started = text.contains("transfer metrics isolated native smoke started");
    Ok(Report {
        passed: exit == 0
            && reports.len() == 2
            && reports
                .iter()
                .all(|r| r.passed && r.checks == 28 && r.step == Step::Finished)
            && local_log_started,
        views: reports,
        local_log_started,
    })
}
