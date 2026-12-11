//! 本机目录共享的窗口适配；目录只来自系统选择器或操作系统启动参数。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use assemble_local_sites::{LocalSites, ServiceView};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::commands::CommandError;
use crate::state::{AppState, MAIN_WINDOW, Notice};

pub const CHANGED: &str = "assemble://local-sites-changed";
pub const FOCUS: &str = "assemble://local-sites-focus";

#[derive(Default)]
pub struct LocalSiteState {
    pub services: LocalSites,
    focus_revision: AtomicU64,
}

pub fn require_main(label: &str) -> Result<(), CommandError> {
    if label == MAIN_WINDOW {
        Ok(())
    } else {
        Err(CommandError::local(
            "FORBIDDEN",
            "local sites require the main window",
        ))
    }
}

fn failure(error: &assemble_local_sites::Error) -> CommandError {
    CommandError::local(error.code(), "local static service operation failed")
}

fn changed<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit_to(MAIN_WINDOW, CHANGED, ());
}

pub fn focus_revision(state: &LocalSiteState) -> String {
    state.focus_revision.load(Ordering::Acquire).to_string()
}

fn focus<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.state::<LocalSiteState>().focus_revision.try_update(
        Ordering::AcqRel,
        Ordering::Acquire,
        |revision| Some(revision.saturating_add(1)),
    );
    crate::state::show_main(app);
    let _ = app.emit_to(MAIN_WINDOW, FOCUS, ());
}

pub async fn choose(app: &AppHandle) -> Result<Option<ServiceView>, CommandError> {
    let (chosen, answer) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |folder| {
        let _ = chosen.send(folder.and_then(|folder| folder.as_path().map(PathBuf::from)));
    });
    let folder = answer.await.map_err(|_| {
        CommandError::local("LOCAL_SITES_START_FAILED", "folder picker unavailable")
    })?;
    let Some(folder) = folder else {
        return Ok(None);
    };
    let service = app
        .state::<LocalSiteState>()
        .services
        .start(folder)
        .await
        .map_err(|error| failure(&error))?;
    changed(app);
    Ok(Some(service))
}

pub async fn stop(app: &AppHandle, id: &str) -> Result<(), CommandError> {
    app.state::<LocalSiteState>()
        .services
        .stop(id)
        .await
        .map_err(|error| failure(&error))?;
    changed(app);
    Ok(())
}

async fn address(app: &AppHandle, id: &str) -> Result<String, CommandError> {
    app.state::<LocalSiteState>()
        .services
        .list()
        .await
        .into_iter()
        .find(|service| service.id == id)
        .and_then(|service| service.urls.into_iter().next())
        .ok_or_else(|| {
            CommandError::local("LOCAL_SITES_NOT_FOUND", "local static service unavailable")
        })
}

pub async fn open(app: &AppHandle, id: &str) -> Result<(), CommandError> {
    app.opener()
        .open_url(address(app, id).await?, None::<&str>)
        .map_err(|_| CommandError::local("BROWSER_UNAVAILABLE", "browser unavailable"))
}

pub async fn copy(app: &AppHandle, id: &str) -> Result<(), CommandError> {
    app.clipboard()
        .write_text(address(app, id).await?)
        .map_err(|_| CommandError::local("CLIPBOARD_UNAVAILABLE", "clipboard unavailable"))
}

/// 独立于登录恢复处理：本机服务不需要账户或公网连接。
pub async fn receive<R: Runtime>(
    app: &AppHandle<R>,
    mut requests: tokio::sync::mpsc::UnboundedReceiver<PathBuf>,
) {
    loop {
        let state = app.state::<AppState>();
        let folder = tokio::select! {
            () = state.lifetime.cancelled() => return,
            folder = requests.recv() => folder,
        };
        let Some(folder) = folder else { return };
        // 先展示页面，慢目录尚未打开时也不能被空闲更新当作无人使用。
        focus(app);
        match app.state::<LocalSiteState>().services.start(folder).await {
            Ok(_) => changed(app),
            Err(_) => state.set_notice(Some(Notice::error(
                "无法开启此文件夹的静态服务，请确认文件夹仍存在且可以读取。",
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_main_window_can_manage_local_folders_and_focus_is_not_consumed() {
        assert!(require_main(MAIN_WINDOW).is_ok());
        assert_eq!(require_main("send").unwrap_err().code, "FORBIDDEN");
        let state = LocalSiteState::default();
        assert_eq!(focus_revision(&state), "0");
        state.focus_revision.store(1, Ordering::Release);
        assert_eq!(focus_revision(&state), "1");
        assert_eq!(focus_revision(&state), "1");
    }

    #[test]
    fn local_service_contract_round_trips_without_filesystem_paths() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../contract/local-sites.json")).unwrap();
        let sites: Vec<ServiceView> = serde_json::from_value(fixture["sites"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&sites).unwrap(), fixture["sites"]);
        assert_ne!(sites[0].port, sites[1].port);
    }
}
