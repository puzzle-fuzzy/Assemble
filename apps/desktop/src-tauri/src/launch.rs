//! 发起发送的入口：右键菜单与拖放把文件交给应用。
//!
//! 首次启动和单实例转交的 `--send` 都进入同一队列，等会话核对完再处理。
//! Windows 资源管理器可能为每个选中的文件启动一次，集中准备文件，再复用发送面板。
//! 拖进主窗口的文件一次性交给应用。
//!
//! 这些路径来自系统（右键菜单、拖放），不是界面：界面从头到尾拿不到它们。

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assemble_device::send_menu;
use assemble_device::static_menu;
use tauri::{AppHandle, Manager, Runtime};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{send_panel, state, state::AppState};

type FileBatch = Vec<PathBuf>;
const LAUNCH_QUIET: Duration = Duration::from_millis(250);
const LAUNCH_MAX_WAIT: Duration = Duration::from_secs(1);

/// 这次启动有没有带着要发送的文件。相对路径按当前工作目录补全。
pub fn files_at_startup<I, S>(arguments: I) -> Option<Vec<PathBuf>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let cwd = std::env::current_dir().unwrap_or_default();
    send_menu::files_to_send(arguments, &cwd)
}

/// 已经在运行的实例收到了另一个实例的参数：带着文件来的就打开发送面板，
/// 否则把主窗口叫到前面。
pub fn forwarded<R: Runtime>(
    app: &AppHandle<R>,
    requests: &UnboundedSender<FileBatch>,
    site_requests: &UnboundedSender<PathBuf>,
    arguments: &[String],
    cwd: &str,
) {
    if arguments
        .iter()
        .any(|argument| argument == static_menu::SERVE_FOLDER_FLAG)
    {
        if let Some(folder) = static_menu::folder_to_serve(arguments, Path::new(cwd)) {
            let _ = site_requests.send(folder);
        } else {
            state::show_main(app);
        }
        return;
    }
    match send_menu::files_to_send(arguments, Path::new(cwd)) {
        Some(files) => {
            if !files.is_empty() {
                let _ = requests.send(files);
            }
        }
        None => state::show_main(app),
    }
}

/// 每次只准备一批启动请求。迟一些到达的路径追加到尚未确认的草稿。
pub async fn receive<R: Runtime>(app: &AppHandle<R>, mut requests: UnboundedReceiver<FileBatch>) {
    let state = app.state::<AppState>();
    loop {
        let files = tokio::select! {
            () = state.lifetime.cancelled() => return,
            files = requests.recv() => files,
        };
        let Some(files) = files else { return };
        let files = collect_launches(files, &mut requests).await;
        if let Err(error) = send_panel::start_from_launch(app, files).await {
            send_panel::report(app, &error);
            state::show_main(app);
        }
    }
}

async fn collect_launches(
    mut files: FileBatch,
    requests: &mut UnboundedReceiver<FileBatch>,
) -> FileBatch {
    let max_wait = tokio::time::Instant::now() + LAUNCH_MAX_WAIT;
    while let Ok(Some(more)) = tokio::time::timeout_at(
        max_wait.min(tokio::time::Instant::now() + LAUNCH_QUIET),
        requests.recv(),
    )
    .await
    {
        files.extend(more);
        if tokio::time::Instant::now() >= max_wait {
            break;
        }
    }
    let mut seen = HashSet::with_capacity(files.len());
    files.retain(|path| seen.insert(path.clone()));
    files
}

/// 有人把文件拖进了主窗口。
pub fn dropped<R: Runtime>(app: &AppHandle<R>, paths: Vec<PathBuf>) {
    open_panel(app.clone(), paths);
}

/// 打开发送面板；没打开成（文件太大、读不出来、只有文件夹）就把原因告诉用户。
pub fn open_panel<R: Runtime>(app: AppHandle<R>, files: Vec<PathBuf>) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = send_panel::start_with(&app, files).await {
            // 原因写在主窗口的提示里，所以把主窗口也叫到前面。
            send_panel::report(&app, &error);
            state::show_main(&app);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn startup_and_forwarded_launches_form_one_ordered_batch() {
        let path = |name| PathBuf::from(name);
        let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let (batch, ()) = tokio::join!(
            collect_launches(vec![path("第一个.txt")], &mut receiver),
            async {
                tokio::task::yield_now().await;
                requests.send(vec![path("有空格 的文件.txt")]).unwrap();
                requests
                    .send(vec![path("第二个.txt"), path("有空格 的文件.txt")])
                    .unwrap();
            },
        );
        assert_eq!(
            batch,
            vec![
                path("第一个.txt"),
                path("有空格 的文件.txt"),
                path("第二个.txt")
            ]
        );
    }

    #[test]
    fn the_first_launch_and_a_forwarded_launch_read_the_arguments_the_same_way() {
        // 两边走的是同一个读法，所以这里只钉住它认不认得这几种启动方式。
        let files = files_at_startup(["assemble.exe", "--send", "notes.txt"]).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].is_absolute());
        assert_eq!(files_at_startup(["assemble.exe", "--background"]), None);
        assert_eq!(files_at_startup(Vec::<&str>::new()), None);
    }
}
