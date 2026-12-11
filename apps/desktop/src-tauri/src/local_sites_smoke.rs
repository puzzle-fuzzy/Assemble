//! 仅使用合成临时目录的可见原生验收，不加载正式会话或用户文件。

use std::path::PathBuf;

use tauri::utils::config::{AppDirectoriesOverride, Csp};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::local_sites::LocalSiteState;

pub fn run(frontend: &str, directory: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let frontend = tauri::Url::parse(frontend)?;
    if frontend.scheme() != "http"
        || frontend.host_str() != Some("127.0.0.1")
        || frontend.port().is_none()
    {
        return Err("SMOKE_LOOPBACK_REQUIRED".into());
    }
    let directory = directory.canonicalize()?;
    if !directory.starts_with(std::env::temp_dir().canonicalize()?) {
        return Err("SMOKE_TEMP_DIRECTORY_REQUIRED".into());
    }
    let mut context = crate::context();
    context.config_mut().identifier = "com.puzzlefuzzy.assemble.localsitessmoke".into();
    context.config_mut().app.app_directories_override =
        Some(AppDirectoriesOverride::Root(directory.join("app")));
    context.config_mut().app.security.dev_csp = Some(Csp::Policy(format!(
        "default-src 'self'; connect-src ipc: http://ipc.localhost {frontend} ws://127.0.0.1:{}; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data:",
        frontend.port().ok_or("SMOKE_PORT_REQUIRED")?
    )));
    context.config_mut().build.dev_url = Some(frontend);
    let output = directory.join("services.json");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(tauri::generate_handler![
            crate::commands::local_sites_list,
            crate::commands::local_sites_choose,
            crate::commands::local_sites_stop,
            crate::commands::local_sites_open,
            crate::commands::local_sites_copy,
            crate::commands::local_sites_focus_revision,
        ])
        .setup(move |app| {
            app.manage(LocalSiteState::default());
            let parent = directory.join("示例站点");
            let child = parent.join("子文件夹");
            std::fs::create_dir_all(&child)?;
            std::fs::write(
                parent.join("index.html"),
                "<!doctype html><title>Parent</title>Parent static site",
            )?;
            std::fs::write(
                child.join("index.html"),
                "<!doctype html><title>Child</title>Child static site",
            )?;
            let services = tauri::async_runtime::block_on(async {
                let state = app.state::<LocalSiteState>();
                state.services.start(parent).await?;
                state.services.start(child).await?;
                Ok::<_, assemble_local_sites::Error>(state.services.list().await)
            })?;
            std::fs::write(&output, serde_json::to_vec_pretty(&services)?)?;
            WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("local-sites-smoke.html".into()),
            )
            .title("Assemble 局域网服务隔离验收")
            .inner_size(980.0, 700.0)
            .build()?;
            Ok(())
        })
        .build(context)?;
    let exit = app.run_return(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            tauri::async_runtime::block_on(app.state::<LocalSiteState>().services.shutdown());
        }
    });
    if exit != 0 {
        return Err("SMOKE_EXIT_FAILED".into());
    }
    Ok(())
}
