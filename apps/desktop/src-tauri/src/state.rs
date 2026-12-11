//! 应用状态：服务是否可达、会话处在哪个阶段、有哪些设备，
//! 以及这些状态如何交给界面。收发的记录在 [`crate::registry`]。
//!
//! 界面只能看到这里定义的 [`Snapshot`]。凭据与系统诊断不在其中；
//! Windows 接收目录仅作为只读显示文字给出，文件操作的路径始终留在 Rust 里。
//!
//! 状态的改动都经过 [`AppState::update`]：改完若与之前不同，就自动推送给界面。
//! 这样既不会漏推，也不会为一次没有变化的改动惊动界面。

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use assemble_client::{Client, OutgoingFile};
use assemble_device::inbox::ReceiveFailure;
use assemble_protocol::account::Account;
use assemble_protocol::device::Device;
use assemble_protocol::drive::{DriveFile, DriveListing};
use assemble_protocol::origin::ServerOrigin;
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::Planner;
use assemble_protocol::sends::{Direction, Send as SendRecord};
use assemble_schedule::ledger::DeliveryLedger;
use assemble_store::secret::{SecretKey, SecretStore, SecretString};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;
use tokio_util::sync::CancellationToken;

use crate::planner::{Compose, PlannerView};
use crate::registry::{
    Cancellation, Destination, DraftView, Next, Registry, TransferFailure, TransferView, Updated,
};

pub(crate) mod snapshot_order;

/// 一次进行中的登录尝试。
#[derive(Debug, Clone)]
pub struct SignIn {
    pub cancel: CancellationToken,
    /// 尝试进行期间一直持有；尝试结束时随记录一起被丢弃。
    _finished: tokio::sync::watch::Sender<bool>,
    /// 等待方用它得知登录流程已经收尾。
    pub finished_signal: tokio::sync::watch::Receiver<bool>,
}

/// 状态变化时发给界面的事件名。
pub const SNAPSHOT_EVENT: &str = "assemble://snapshot";

/// 主窗口的标签。
pub const MAIN_WINDOW: &str = "main";

/// 由登录项启动时附带的参数：这时不弹窗口。
pub const BACKGROUND_ARG: &str = "--background";

/// 连接的是哪一套服务。由构建时定下的服务地址决定，不从界面输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceTarget {
    Development,
    Production,
}

impl ServiceTarget {
    /// 按地址判断，而不是按调试还是发布：HTTPS 是正式服务，
    /// 回环地址上的 HTTP 是本地开发服务。一个指向本机的发布构建，
    /// 界面上也该如实说它是本地开发服务。
    pub fn for_origin(origin: &ServerOrigin) -> Self {
        if origin.is_secure() {
            Self::Production
        } else {
            Self::Development
        }
    }
}

/// 与服务端之间那条事件流的状态。别的设备在不在线，靠它才知道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamState {
    /// 没有登录，所以也没有事件流。
    Off,
    Connecting,
    Connected,
    /// 断了，正在自动重连。
    Reconnecting,
}

/// 服务连接的目标，以及它现在能不能连上。显示用的名字由界面决定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceView {
    pub target: ServiceTarget,
    /// 还没探测过时为 `None`。
    pub reachable: Option<bool>,
    pub stream: StreamState,
}

/// 界面上显示的账户信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
}

impl From<&Account> for AccountView {
    fn from(account: &Account) -> Self {
        Self {
            id: account.id.clone(),
            username: account.username.clone(),
            display_name: account.display_name.clone(),
            email: account.email.clone(),
            avatar_url: account.avatar_url.clone(),
        }
    }
}

/// 一台设备在界面上的样子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    /// `windows`、`macos` 或 `linux`。
    pub platform: String,
    pub online: bool,
}

impl From<&Device> for DeviceView {
    fn from(device: &Device) -> Self {
        Self {
            id: device.id.clone(),
            name: device.name.clone(),
            platform: device.platform.as_str().to_owned(),
            online: device.online,
        }
    }
}

/// 会话所处的阶段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum SessionView {
    SignedOut,
    /// 已在系统浏览器打开登录页，等待用户确认。
    SigningIn,
    SignedIn {
        account: AccountView,
        /// 这台安装在本账户里的身份。
        device: DeviceView,
    },
}

/// 确认发送时必须仍是用户看到的那份名单，不能消费后台刚追加的新草稿。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftQueueError {
    Missing,
    Changed,
}

impl SessionView {
    /// 这台设备自己的标识；没登录时为 `None`。
    pub fn device_id(&self) -> Option<&str> {
        match self {
            Self::SignedIn { device, .. } => Some(device.id.as_str()),
            Self::SignedOut | Self::SigningIn => None,
        }
    }
}

/// 开机启动在系统里的实际状态。以系统为准，不以点击为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchState {
    Enabled,
    Disabled,
    /// 当前运行方式不支持，例如未打包的开发运行。
    Unsupported,
    /// 系统没有给出明确答复，例如 macOS 上等待用户批准。
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    Info,
    Error,
}

/// 给用户看的一条结果提示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub kind: NoticeKind,
    pub message: String,
}

impl Notice {
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Info,
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            message: message.into(),
        }
    }
}

/// 接收位置的显示信息。Windows 按用户要求显示完整目录，其他平台保留简称。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveView {
    /// 用户选的文件夹的名字；用默认位置（下载/Assemble）时为 `None`。
    pub custom_folder: Option<String>,
    /// 仅供 Windows 的“接收位置”展示；界面不能把它作为文件操作参数传回。
    pub display_path: Option<String>,
}

impl ReceiveView {
    fn for_folder(folder: Option<&std::path::Path>, downloads: &std::path::Path) -> Self {
        Self::for_platform(folder, downloads, cfg!(windows))
    }

    fn for_platform(
        folder: Option<&std::path::Path>,
        downloads: &std::path::Path,
        windows: bool,
    ) -> Self {
        Self {
            custom_folder: folder
                .and_then(std::path::Path::file_name)
                .map(|name| name.to_string_lossy().into_owned()),
            display_path: windows.then(|| {
                let directory = folder.map_or_else(
                    || assemble_device::receive::default_directory(downloads),
                    std::path::Path::to_path_buf,
                );
                receive_path_text(&directory)
            }),
        }
    }
}

/// 规范化会给 Windows 路径加 verbatim 前缀；展示时换回用户熟悉、可复制的写法。
/// 只生成文字，实际读写继续使用 Rust 保存的原始路径。
fn receive_path_text(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.get(1..3) == Some(":\\")
    {
        return rest.to_owned();
    }
    text.into_owned()
}

/// 自动更新走到了哪一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateState {
    /// 这个构建不自动更新：连的不是正式服务。
    Unsupported,
    /// 还没查过。
    Idle,
    Checking,
    /// 已经是最新，或者服务端还没有发布给这个平台的更新。
    UpToDate,
    Downloading,
    /// 新版已经在手（macOS 上应用包已经换掉），下一次启动就是它。
    Ready,
    /// 上一步没成；原因在 [`UpdateView::error`] 里。
    Failed,
}

/// 自动更新在界面上看得到的状态。更新只从 Rust 这边驱动，界面不碰更新插件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub state: UpdateState,
    /// 新版本的版本号；还没查到新版时为 `None`。
    pub version: Option<String>,
    /// 已经下载了多少字节、总共多少；没在下载时为 `None`。
    pub received: Option<u64>,
    pub total: Option<u64>,
    /// 上一次查完的时刻（纪元毫秒）；还没查过时为 `None`。
    pub checked_at: Option<i64>,
    /// 失败时的稳定错误码。
    pub error: Option<String>,
}

impl UpdateView {
    fn initial(supported: bool) -> Self {
        Self {
            state: if supported {
                UpdateState::Idle
            } else {
                UpdateState::Unsupported
            },
            version: None,
            received: None,
            total: None,
            checked_at: None,
            error: None,
        }
    }
}

/// 界面在任一时刻能看到的全部状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(rename = "snapshotRevision")]
    pub revision: snapshot_order::SnapshotRevision,
    #[serde(default)]
    pub content_revisions:
        std::collections::BTreeMap<assemble_protocol::content::ContentResource, String>,
    #[serde(default)]
    pub remote: assemble_protocol::remote::RemoteView,
    #[serde(default)]
    pub system_notifications: assemble_protocol::system_notifications::SystemNotifications,
    pub downloads: assemble_protocol::downloads::DownloadsView,
    pub service: ServiceView,
    pub session: SessionView,
    /// 账户里的全部设备，包括这台自己，按注册先后排列。没登录时为空。
    pub devices: Vec<DeviceView>,
    /// 最近的传输，新的在前。没登录时为空。
    pub transfers: Vec<TransferView>,
    /// 用户挑好、还没决定发给谁的文件。没有草稿时为 `None`。
    pub draft: Option<DraftView>,
    /// 云盘里的文件与空间。没登录时为 `None`。
    pub drive: Option<DriveView>,
    pub drive_tree: Option<assemble_protocol::drive_tree::Listing>,
    pub drive_trash: Option<assemble_protocol::drive_trash::Listing>,
    /// Windows 右键菜单"用 Assemble 发送"的状态。
    pub send_menu: SendMenuState,
    pub receive: ReceiveView,
    pub launch_at_login: LaunchState,
    pub notice: Option<Notice>,
    /// 日程、提醒与还没读的通知。没登录、或名单还没拿回来时为 `None`。
    pub planner: Option<PlannerView>,
    pub planner_sync: crate::planner::SyncView,
    /// 这台电脑到点时不弹提醒。
    pub planner_muted: bool,
    pub update: UpdateView,
}

/// 云盘里的一个文件在界面上的样子。摘要不给界面：用不上。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveFileView {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub created_at: Timestamp,
}

/// 云盘在界面上的样子：有哪些文件，空间用了多少。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveView {
    /// 新的在前。
    pub items: Vec<DriveFileView>,
    pub used_bytes: u64,
    pub limit_bytes: u64,
}

impl From<&DriveListing> for DriveView {
    fn from(listing: &DriveListing) -> Self {
        Self {
            items: listing
                .items
                .iter()
                .map(|file| DriveFileView {
                    id: file.id.clone(),
                    name: file.name.clone(),
                    size: file.size,
                    created_at: file.created_at,
                })
                .collect(),
            used_bytes: listing.used_bytes,
            limit_bytes: listing.limit_bytes,
        }
    }
}

/// 文件收到之后怎么告诉用户。桌面壳用系统通知；测试里用一个不弹窗的实现，
/// 免得跑一次测试就在屏幕上冒出一条通知。
pub trait Notifier: Send + Sync {
    /// `handle` 是这条通知的标识：用户点它时，按它找回要显示的文件。
    fn received(&self, handle: i32, peer: &str, file_name: &str, fell_back: bool);
    /// 一条日程或提醒到点了。`handle` 同样是点通知时找回它的标识。
    fn reminder(&self, handle: i32, title: &str, body: &str);
}

/// 本机的设置，保存在应用数据目录里。不随账户变化：换个人登录，文件还是存到同一个地方。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// 不设置时允许助手下载；用户开关只影响这台电脑。
    pub assistant_downloads_allowed: Option<bool>,
    /// 用户选的接收文件夹（规范路径）；`None` 表示默认位置。
    pub receive_directory: Option<PathBuf>,
    /// Windows 右键菜单"用 Assemble 发送"要不要有；`None` 表示默认（有）。
    pub send_menu: Option<bool>,
    /// 这台电脑上已经弹过系统通知的日程与提醒。名单每次都带着全部未读的通知，
    /// 靠它知道哪几条已经弹过，断线重连之后不重复弹。
    pub delivered: DeliveryLedger,
    /// 这台电脑到点时不弹提醒：只想看列表、不想它响的那些电脑用。默认要弹。
    pub planner_muted: bool,
}

/// Windows 右键菜单"用 Assemble 发送"在这台电脑上的状态。以注册表为准，不以点击为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SendMenuState {
    Enabled,
    Disabled,
    /// 当前运行方式不支持：不是 Windows，或者未打包的开发运行。
    Unsupported,
}

/// 读写已保存会话时的失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionStoreError {
    #[error("the system credential store is unavailable")]
    Unavailable,
    #[error("the stored session could not be read")]
    Unreadable,
    #[error("the system credential store rejected the request")]
    Rejected,
}

/// 保存在系统钥匙串里的设备令牌与它对应的公开信息。
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSession {
    token: String,
    account: Account,
    device: Device,
}

/// 钥匙串里取出来的一整套会话。令牌只以 [`SecretString`] 的形式存在。
#[derive(Debug, Clone)]
pub struct Stored {
    pub token: SecretString,
    pub account: Account,
    pub device: Device,
}

/// 界面能看到的那部分状态。改动都经过 [`AppState::update`]。
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    content_revisions: std::collections::BTreeMap<assemble_protocol::content::ContentResource, u64>,
    remote: assemble_protocol::remote::RemoteView,
    downloads: assemble_protocol::downloads::DownloadsView,
    service: ServiceView,
    session: SessionView,
    devices: Vec<DeviceView>,
    /// 收发的记录与待发送的草稿。它同时是后台任务的队列。
    registry: Registry,
    /// 云盘最近一次的名单；拿不到时留着上一份。
    drive: Option<DriveListing>,
    drive_tree: Option<assemble_protocol::drive_tree::Listing>,
    drive_trash: Option<assemble_protocol::drive_trash::Listing>,
    /// 右键菜单的状态：由设置与本机的注册表决定。启动时定下，改动时更新。
    send_menu: SendMenuState,
    receive: ReceiveView,
    notice: Option<Notice>,
    /// 服务端最近一次给的名单；拿不到时留着上一份。没登录时为 `None`。
    /// 接下来七天的场次在每次出快照时重算，所以过了零点"今天"自然就换了。
    planner: Option<Planner>,
    planner_sync: crate::planner::sync::Sync,
    /// 点开某条通知之后要定位到的那一条。它已读或换了一份账户之后清掉。
    planner_focus: Option<String>,
    /// 最近弹过的系统通知：`handle` 对应哪一条通知。点通知时按 `handle` 找回它。
    planner_handles: Vec<(i32, String)>,
    /// 这台电脑到点时不弹提醒。
    planner_muted: bool,
    /// 现在要摆出哪张新建表单（托盘的"新建提醒…"用过的记号）。表单交上去或收起时清掉。
    planner_compose: Option<Compose>,
    /// 自动更新的状态。改它经过 [`AppState::set_update`]，顺便让托盘跟上。
    update: UpdateView,
}

impl View {
    fn with_receive_folder(
        mut self,
        folder: Option<&std::path::Path>,
        downloads: &std::path::Path,
    ) -> Self {
        self.receive = ReceiveView::for_folder(folder, downloads);
        self
    }

    fn with_send_menu(mut self, send_menu: SendMenuState) -> Self {
        self.send_menu = send_menu;
        self
    }

    fn with_planner_muted(mut self, muted: bool) -> Self {
        self.planner_muted = muted;
        self
    }

    /// 这份状态交给界面的样子。`launch_at_login` 由调用方提供：它要问系统，不该在持锁时问。
    fn snapshot(&self, launch_at_login: LaunchState) -> Snapshot {
        Snapshot {
            revision: snapshot_order::SnapshotRevision::default(),
            content_revisions: self
                .content_revisions
                .iter()
                .map(|(resource, revision)| (*resource, revision.to_string()))
                .collect(),
            remote: self.remote.clone(),
            system_notifications:
                assemble_protocol::system_notifications::SystemNotifications::default(),
            downloads: self.downloads.clone(),
            service: self.service.clone(),
            session: self.session.clone(),
            devices: self.devices.clone(),
            transfers: self.registry.views(),
            draft: self.registry.draft_view(),
            drive: self.drive.as_ref().map(DriveView::from),
            drive_tree: self.drive_tree.clone(),
            drive_trash: self.drive_trash.clone(),
            send_menu: self.send_menu,
            receive: self.receive.clone(),
            launch_at_login,
            notice: self.notice.clone(),
            planner: self.planner.as_ref().map(|planner| {
                crate::planner::view(planner, self.planner_focus.as_deref(), self.planner_compose)
            }),
            planner_sync: self.planner_sync.view.clone(),
            planner_muted: self.planner_muted,
            update: self.update.clone(),
        }
    }

    fn initial(origin: &ServerOrigin) -> Self {
        Self {
            content_revisions: std::collections::BTreeMap::new(),
            remote: assemble_protocol::remote::RemoteView::default(),
            downloads: assemble_protocol::downloads::DownloadsView::default(),
            service: ServiceView {
                target: ServiceTarget::for_origin(origin),
                reachable: None,
                stream: StreamState::Off,
            },
            session: SessionView::SignedOut,
            devices: Vec::new(),
            registry: Registry::default(),
            drive: None,
            drive_tree: None,
            drive_trash: None,
            send_menu: SendMenuState::Unsupported,
            receive: ReceiveView {
                custom_folder: None,
                display_path: None,
            },
            notice: None,
            planner: None,
            planner_sync: crate::planner::sync::Sync::default(),
            planner_focus: None,
            planner_handles: Vec::new(),
            planner_muted: false,
            planner_compose: None,
            update: UpdateView::initial(crate::update::enabled(origin)),
        }
    }
}

pub struct AppState<R: tauri::Runtime = tauri::Wry> {
    pub file_previews: crate::drive_preview::Previews,
    pub drive_queries: crate::drive_tree::Queries,
    pub trash_queries: crate::drive_tree::Queries,
    pub remote_runtime: crate::remote::Runtime,
    transfer_history: Mutex<crate::transfer_history::HistoryStore>,
    recovery: Mutex<crate::transfer_recovery::RecoveryStore>,
    system_inbox: Mutex<crate::system_notifications::Inbox>,
    app: AppHandle<R>,
    pub client: Client,
    /// 系统钥匙串。不可用时为 `None`，此时拒绝登录，而不是把凭据放在别处。
    secrets: Option<Arc<dyn SecretStore>>,
    stored_session_key: SecretKey,
    view: Mutex<View>,
    snapshot_order: snapshot_order::Publisher,
    pub(crate) send_window_lock: tokio::sync::Mutex<()>,
    /// 正在进行的登录尝试；没有时为 `None`。
    sign_in: Mutex<Option<SignIn>>,
    /// 当前这一次登录的后台任务。退出登录或重新登录时取消，换上新的。
    session_cancel: Mutex<CancellationToken>,
    /// 每登录一次加一。后台任务靠它知道该换一条事件流了。
    session_epoch: tokio::sync::watch::Sender<u64>,
    /// 应用退出时触发，用来结束所有后台任务。
    pub lifetime: CancellationToken,
    /// 正在接收的文件各自的取消令牌：对方撤回时用来停下那一次接收。
    active: Mutex<Vec<(String, CancellationToken)>>,
    /// 传输记录一有变化就叫醒接收任务。
    transfers_changed: tokio::sync::Notify,
    /// 下一条系统通知的标识。
    next_handle: AtomicI32,
    settings: Mutex<Settings>,
    /// 系统的"下载"目录：默认的接收位置在它之下。
    downloads: PathBuf,
    notifier: Arc<dyn Notifier>,
}

impl<R: tauri::Runtime> AppState<R> {
    pub fn new(
        app: AppHandle<R>,
        client: Client,
        secrets: Option<Arc<dyn SecretStore>>,
        settings: Settings,
        downloads: PathBuf,
        notifier: Arc<dyn Notifier>,
    ) -> Self {
        let origin = client.origin().as_str().to_owned();
        let (session_epoch, _) = tokio::sync::watch::channel(0);
        let view = Mutex::new(
            View::initial(client.origin())
                .with_receive_folder(settings.receive_directory.as_deref(), &downloads)
                .with_send_menu(crate::send_menu::state(&settings))
                .with_planner_muted(settings.planner_muted),
        );
        Self {
            transfer_history: Mutex::new(crate::transfer_history::HistoryStore::new(&origin)),
            recovery: Mutex::new(crate::transfer_recovery::RecoveryStore::new(&origin)),
            file_previews: crate::drive_preview::Previews::default(),
            drive_queries: crate::drive_tree::Queries::default(),
            trash_queries: crate::drive_tree::Queries::default(),
            remote_runtime: crate::remote::Runtime::default(),
            system_inbox: Mutex::new(crate::system_notifications::Inbox::default()),
            app,
            client,
            secrets,
            // 条目名按服务来源区分：换一个服务端就是另一套登录状态。
            stored_session_key: SecretKey::new(
                format!("assemble.device-session:{origin}"),
                "current",
            ),
            view,
            snapshot_order: snapshot_order::Publisher::default(),
            send_window_lock: tokio::sync::Mutex::new(()),
            sign_in: Mutex::new(None),
            session_cancel: Mutex::new(CancellationToken::new()),
            session_epoch,
            lifetime: CancellationToken::new(),
            active: Mutex::new(Vec::new()),
            transfers_changed: tokio::sync::Notify::new(),
            next_handle: AtomicI32::new(1),
            settings: Mutex::new(settings),
            downloads,
            notifier,
        }
    }

    pub fn app(&self) -> &AppHandle<R> {
        &self.app
    }

    /// 能否把登录状态保存到系统钥匙串。
    pub fn can_persist_session(&self) -> bool {
        self.secrets.is_some()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.capture_current(false)
    }

    fn publish_current(&self) -> Snapshot {
        self.capture_current(true)
    }

    fn capture_current(&self, publish: bool) -> Snapshot {
        // 轮到本次捕获后再查询系统与业务状态，不能复用触发者留下的旧克隆。
        self.snapshot_order.capture(
            publish,
            |revision| {
                let launch_at_login = launch_state(&self.app);
                let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
                let mut snapshot = view.snapshot(launch_at_login);
                snapshot.revision = revision;
                // 持有视图直到通知观察完成；较晚的旧账户观察不能恢复或撤销当前账户的问题。
                snapshot.system_notifications = self
                    .system_inbox
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .observe(&snapshot, self.client.origin().as_str());
                snapshot
            },
            |snapshot| {
                // 单一队列依序发送，监听器回调期间没有发布、视图、通知或持久化锁。
                let _ = self.app.emit(SNAPSHOT_EVENT, snapshot);
            },
        )
    }

    pub fn attach_system_notifications(&self, path: PathBuf) {
        self.system_inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .attach(path);
    }

    pub fn refresh_system_notifications(&self) -> Snapshot {
        self.system_inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refresh();
        self.publish_current()
    }

    pub fn read_system_notifications(
        &self,
        items: &[assemble_protocol::system_notifications::SystemNotificationRead],
    ) -> Result<Snapshot, ()> {
        let launch_at_login = launch_state(&self.app);
        {
            let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
            let current = view.snapshot(launch_at_login);
            self.system_inbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read(&current, self.client.origin().as_str(), items)?;
        }
        Ok(self.publish_current())
    }

    /// 改动状态。与之前不同才推送给界面。
    pub fn update(&self, change: impl FnOnce(&mut View)) {
        let ((), changed) = revise(&self.view, change);
        if changed {
            self.publish_current();
        }
    }

    /// 丢掉一条提示。界面已经看过的提示不该一直挂着。
    pub fn dismiss_notice(&self) {
        self.update(|view| view.notice = None);
    }

    pub fn content_changed(&self, resources: &[assemble_protocol::content::ContentResource]) {
        self.update(|view| {
            for resource in resources {
                let revision = view.content_revisions.entry(*resource).or_default();
                *revision = revision.saturating_add(1);
            }
        });
    }

    pub fn set_reachable(&self, reachable: bool) {
        self.update(|view| view.service.reachable = Some(reachable));
    }

    pub fn set_remote(&self, remote: assemble_protocol::remote::RemoteView) {
        self.update(|view| view.remote = remote);
    }

    pub fn set_stream(&self, stream: StreamState) {
        self.update(|view| view.service.stream = stream);
    }

    pub fn set_session(&self, session: SessionView) {
        let mut history = self
            .transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut recovery = self.recovery.lock().unwrap_or_else(PoisonError::into_inner);
        let ((), changed) = revise(&self.view, |view| {
            if let SessionView::SignedIn { account, device } = &session {
                if view
                    .registry
                    .preserve_draft_sequence(|registry| history.restore(&account.id, registry))
                    .is_err()
                {
                    tracing::warn!("the transfer history could not be restored");
                }
                if recovery
                    .restore(&account.id, &device.id, &mut view.registry)
                    .is_err()
                {
                    view.notice = Some(Notice::error(
                        "无法读取传输恢复记录，请保留原文件并重新启动应用。",
                    ));
                }
            } else {
                recovery.detach();
                history.detach();
                view.registry.clear();
            }
            if view.session.device_id() != session.device_id() {
                view.planner = None;
                view.planner_sync = crate::planner::sync::Sync::default();
                view.planner_focus = None;
            }
            if view.session.device_id() != session.device_id() {
                view.content_revisions.clear();
            }
            view.session = session;
        });
        drop(recovery);
        drop(history);
        if changed {
            self.publish_current();
        }
    }

    pub fn attach_transfer_recovery(&self, path: PathBuf) {
        if self
            .recovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .attach(path)
            .is_err()
        {
            self.set_notice(Some(Notice::error(
                "无法读取传输恢复记录，请保留原文件并重新启动应用。",
            )));
        }
    }
    pub fn attach_transfer_history(
        &self,
        path: PathBuf,
    ) -> Result<(), assemble_store::json::StoreError> {
        let mut history = self
            .transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        history.attach(path);
        let (result, changed) = revise(&self.view, |view| {
            if let SessionView::SignedIn { account, .. } = &view.session {
                history.restore(&account.id, &mut view.registry)
            } else {
                Ok(())
            }
        });
        drop(history);
        if changed {
            self.publish_current();
        }
        result
    }

    pub fn flush_transfer_history(&self) -> Result<(), assemble_store::json::StoreError> {
        let mut history = self
            .transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut recovery = self.recovery.lock().unwrap_or_else(PoisonError::into_inner);
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        recovery.persist(&view.registry)?;
        history.persist(&view.registry)
    }
    pub fn protected_staging(&self) -> Option<Vec<(PathBuf, String)>> {
        self.recovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .protected_staging()
    }

    pub fn clear_transfer_history(&self) -> Result<(), assemble_store::json::StoreError> {
        self.transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear()
    }

    /// 自动更新现在的样子。
    pub fn update_view(&self) -> UpdateView {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update
            .clone()
    }

    /// 改自动更新的状态。托盘上那一项的文字在状态换步的时候由更新那一路刷新，
    /// 不在这里刷：下载进度一秒能来很多次。
    pub fn set_update(&self, change: impl FnOnce(&mut UpdateView)) {
        self.update(|view| change(&mut view.update));
    }

    /// 换上账户里当前的设备列表。
    pub fn set_devices(&self, devices: impl IntoIterator<Item = DeviceView>) {
        self.update(|view| view.devices = devices.into_iter().collect());
    }

    pub fn set_notice(&self, notice: Option<Notice>) {
        self.update(|view| view.notice = notice);
    }

    pub fn record_session_expired(&self) {
        self.system_inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expired();
    }

    pub fn set_downloads(&self, downloads: assemble_protocol::downloads::DownloadsView) {
        self.system_inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .downloads_ready();
        self.update(|view| view.downloads = downloads);
    }

    /// 账户里的一台设备。
    pub fn device(&self, id: &str) -> Option<DeviceView> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .devices
            .iter()
            .find(|device| device.id == id)
            .cloned()
    }

    /// 这台设备自己的标识；没登录时为 `None`。
    pub fn device_id(&self) -> Option<String> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .session
            .device_id()
            .map(ToOwned::to_owned)
    }

    pub fn account_id(&self) -> Option<String> {
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        match &view.session {
            SessionView::SignedIn { account, .. } => Some(account.id.clone()),
            _ => None,
        }
    }

    // ---- 登录尝试 ----

    /// 当前正在进行的登录尝试。
    pub fn sign_in_attempt(&self) -> Option<SignIn> {
        self.sign_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 登记一次新的登录尝试；已经有尝试在进行时返回 `None`。
    pub fn begin_sign_in(&self) -> Option<(CancellationToken, tokio::sync::watch::Receiver<bool>)> {
        let mut sign_in = self.sign_in.lock().unwrap_or_else(PoisonError::into_inner);
        if sign_in.is_some() {
            return None;
        }
        let cancel = self.lifetime.child_token();
        let (finished, receiver) = tokio::sync::watch::channel(false);
        *sign_in = Some(SignIn {
            cancel: cancel.clone(),
            _finished: finished,
            finished_signal: receiver.clone(),
        });
        Some((cancel, receiver))
    }

    /// 结束一次登录尝试。
    pub fn end_sign_in(&self, attempt: &CancellationToken) {
        let mut sign_in = self.sign_in.lock().unwrap_or_else(PoisonError::into_inner);
        if sign_in
            .as_ref()
            .is_some_and(|sign_in| sign_in.cancel == *attempt)
        {
            *sign_in = None;
        }
    }

    // ---- 登录会话 ----

    /// 开始一次新的登录会话：旧会话的后台任务到此为止，并通知后台任务重新开始。
    pub fn begin_session(&self) {
        // 捕获会话也持这把视图锁：不能在新 token 与旧 epoch 的间隙登记一条无人完成的请求。
        let ((), changed) = revise(&self.view, |view| {
            let old = std::mem::replace(
                &mut *self
                    .session_cancel
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                self.lifetime.child_token(),
            );
            old.cancel();
            view.planner = None;
            view.planner_sync = crate::planner::sync::Sync::default();
            view.planner_focus = None;
            self.session_epoch
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        });
        if changed {
            self.publish_current();
        }
    }

    /// 当前登录会话的取消令牌。只在登录期间有效，退出或重新登录时触发。
    pub fn session_cancel(&self) -> CancellationToken {
        self.session_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 登录会话的更替通知。每次登录之后都会变一次。
    pub fn session_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.session_epoch.subscribe()
    }

    /// 结束登录会话：后台任务停下来，与账户有关的状态清空。
    pub fn end_session(&self) {
        self.file_previews.close(None);
        self.drive_queries.clear();
        self.trash_queries.clear();
        self.remote_runtime.cancel_all();
        self.set_remote(assemble_protocol::remote::RemoteView::default());
        self.transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .detach();
        self.recovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .detach();
        self.session_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cancel();
        self.session_epoch
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        // 传输记录属于那个账户：文件留在接收目录里，但名单不留给下一个登录的人。
        self.set_devices(Vec::new());
        self.registry(Registry::clear);
        self.set_drive(None);
        self.set_drive_tree(None);
        self.update(|view| view.drive_trash = None);
        self.set_planner(None);
        // 托盘里点过的"新建提醒…"也不留给下一个登录的人：不该一登录就冒出一张表单。
        self.set_planner_compose(None);
        self.set_stream(StreamState::Off);
    }

    /// 系统的"下载"目录。默认的接收位置是它之下的 `Assemble`。
    pub fn downloads_dir(&self) -> &std::path::Path {
        &self.downloads
    }

    /// 本机的设置。
    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 换一个接收文件夹；传 `None` 回到默认位置。
    pub fn set_receive_folder(&self, folder: Option<&std::path::Path>) {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .receive_directory = folder.map(ToOwned::to_owned);
        let receive = ReceiveView::for_folder(folder, &self.downloads);
        self.update(|view| view.receive = receive);
    }

    /// 右键菜单的状态变了（用户在设置里开关了它）。
    pub fn set_send_menu(&self, enabled: bool) {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send_menu = Some(enabled);
        let state = if enabled {
            SendMenuState::Enabled
        } else {
            SendMenuState::Disabled
        };
        self.update(|view| view.send_menu = state);
    }

    /// 改动传输记录表；有变化才推送给界面。返回改动函数的结果。
    fn registry<T>(&self, change: impl FnOnce(&mut Registry) -> T) -> T {
        self.registry_view(|view| change(&mut view.registry))
    }

    /// 会话归属、草稿版本与传输变更共用同一视图锁；持久化保持既有锁顺序。
    fn registry_view<T>(&self, change: impl FnOnce(&mut View) -> T) -> T {
        let mut history = self
            .transfer_history
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut recovery = self.recovery.lock().unwrap_or_else(PoisonError::into_inner);
        let (result, changed) = revise(&self.view, |view| {
            let before = view.registry.clone();
            let result = change(view);
            view.registry.refresh_metrics(Instant::now());
            if recovery.active() && recovery.persist(&view.registry).is_err() {
                view.registry = before;
                view.notice = Some(Notice::error(
                    "无法保存传输恢复记录，请检查本机存储后重新启动应用。",
                ));
            }
            if history.persist(&view.registry).is_err() {
                tracing::warn!("the transfer history could not be saved");
            }
            result
        });
        drop(recovery);
        drop(history);
        if changed {
            self.publish_current();
        }
        result
    }

    /// 核对会话与修改共用视图锁，迟到结果不能命中新账户碰巧同名的任务。
    pub(crate) fn transfer_session<T>(
        &self,
        epoch: u64,
        cancel: &CancellationToken,
        change: impl FnOnce(&mut Registry) -> T,
    ) -> Option<T> {
        let result = self.registry(|registry| {
            if cancel.is_cancelled() || *self.session_changes().borrow() != epoch {
                None
            } else {
                Some(change(registry))
            }
        });
        self.transfers_changed.notify_one();
        if self
            .recovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ready()
        {
            result
        } else {
            None
        }
    }
    pub fn pause_upload(&self, id: &str) -> bool {
        let paused = self.registry(|registry| registry.pause_upload(id));
        if paused {
            self.stop_transfer(id);
            self.transfers_changed.notify_one();
        }
        paused
    }
    pub fn resume_upload(&self, id: &str) -> bool {
        let resumed = self.registry(|registry| registry.resume_upload(id));
        if resumed {
            self.transfers_changed.notify_one();
        }
        resumed
    }

    // ---- 传输 ----

    /// 别的设备发来了一个文件，或者服务端还在等这台设备处理它。
    pub fn offer(&self, send: &SendRecord) {
        self.registry(|registry| registry.offer(send));
        self.transfers_changed.notify_one();
    }

    /// 服务端说一次发送变了。返回 `true` 表示文件其实到了服务端，而本机已经放弃了：
    /// 调用方要去服务端撤回。
    pub fn updated(&self, send: &SendRecord) -> bool {
        // 收到的文件还在接收途中时对面撤回了：那一次接收到此为止。
        if send.direction == Direction::In && send.state.is_terminal() {
            self.stop_transfer(&send.id);
        }
        self.registry(|registry| registry.updated(send)) == Updated::Withdraw
    }

    /// 服务端还在等着交出去的这次发送，是不是本机已经放弃的那一个。
    pub fn abandoned(&self, send: &SendRecord) -> bool {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .abandoned(send)
    }

    /// 服务端已经不认这条记录了（列表里找不到）：本机也不必再留着它。
    pub fn forget_transfer(&self, id: &str) {
        self.registry(|registry| registry.forget(id));
    }

    /// 后台任务该做的下一件事。
    pub fn next_job(&self) -> Next {
        if !self
            .recovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ready()
        {
            return Next::Nothing;
        }
        self.registry(|registry| registry.next_job(Instant::now()))
    }

    /// 等待传输记录发生变化。
    pub async fn wait_for_transfers(&self) {
        self.transfers_changed.notified().await;
    }

    /// 领取一个排着队的文件去收：别的设备发来的，或者云盘里的。
    #[cfg(test)]
    pub fn begin_receive(&self, id: &str) -> Option<crate::registry::Delivery> {
        self.registry(|registry| registry.begin_receive(id))
    }

    /// 领取一个排着队的文件去发。
    #[cfg(test)]
    pub fn begin_send(&self, id: &str) -> Option<crate::registry::Outgoing> {
        self.registry(|registry| registry.begin_send(id))
    }

    /// 这一次传输可以被打断：取消时按标识找到它。
    pub fn track_transfer(&self, id: &str, cancel: CancellationToken) -> TrackedTransfer<'_, R> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id.to_owned(), cancel.clone()));
        TrackedTransfer {
            state: self,
            id: id.to_owned(),
        }
    }

    /// 停下正在进行的那一次传输。没在进行时什么都不做。
    pub fn stop_transfer(&self, id: &str) {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        let (stopped, untouched): (Vec<_>, Vec<_>) = std::mem::take(&mut *active)
            .into_iter()
            .partition(|(tracked, _)| tracked == id);
        *active = untouched;
        drop(active);
        for (_, cancel) in stopped {
            cancel.cancel();
        }
    }

    /// 计时刷新不改业务账本，暂停、完成与旧历史均不会自行产生新任务。
    pub fn refresh_transfer_metrics(&self) {
        self.update(|view| view.registry.refresh_metrics(Instant::now()));
    }

    /// 收到的文件已经存好，回执还没发。
    pub fn receive_completed(&self, id: &str, name: &str, path: PathBuf, handle: i32) {
        let received = self.registry_view(|view| {
            let already_saved = view.registry.saved_file(id).is_some();
            view.registry.receive_completed(id, name, path, handle);
            if already_saved {
                return None;
            }
            let SessionView::SignedIn { account, .. } = &view.session else {
                return None;
            };
            let transfer = view.registry.views().into_iter().find(|transfer| {
                transfer.id == id && transfer.phase == crate::registry::TransferPhase::Complete
            })?;
            Some((account.id.clone(), transfer))
        });
        if let Some((account, transfer)) = received {
            let changed = {
                // 恢复账本写入可能回滚完成状态；只为仍属于当前账户且已提交的收件登记消息。
                let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
                let committed = matches!(&view.session, SessionView::SignedIn { account: current, .. } if current.id == account)
                    && view.registry.saved_file(id).is_some();
                committed
                    && self
                        .system_inbox
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .received(&account, self.client.origin().as_str(), &transfer)
            };
            if changed {
                self.publish_current();
            }
        }
        self.transfers_changed.notify_one();
    }

    /// 收不下来。回执还没发。
    pub fn receive_failed(&self, id: &str, failure: TransferFailure) {
        self.registry(|registry| registry.receive_failed(id, failure));
        self.transfers_changed.notify_one();
    }

    /// 这次没成，过一会儿再从头收一遍。
    pub fn retry_receive(&self, id: &str) {
        self.registry(|registry| registry.retry_receive(id, Instant::now()));
    }

    /// 回执没发出去，过一会儿再补。
    pub fn retry_settle(&self, id: &str) {
        self.registry(|registry| registry.retry_settle(id, Instant::now()));
    }

    /// 回执发出去了，或者服务端本来就知道结局。
    pub fn transfer_settled(&self, id: &str) {
        self.registry(|registry| registry.settled(id));
    }

    /// 需要补发回执的记录。
    pub fn settlement_attempt(&self, id: &str) -> Option<u32> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .settlement_attempt(id)
    }

    /// 需要补发回执的记录。
    pub fn settlement_of(&self, id: &str) -> Option<(SendRecord, Option<ReceiveFailure>)> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .settlement_of(id)
    }

    /// 一个已经收到的文件在本机的位置。
    pub fn saved_file(&self, id: &str) -> Option<PathBuf> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .saved_file(id)
    }

    /// 用户点了某条通知：它说的那个文件在哪。
    pub fn saved_file_for_handle(&self, handle: i32) -> Option<PathBuf> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .saved_file_for_handle(handle)
    }

    // ---- 发出的 ----

    // ---- 云盘 ----

    /// 换上服务端给的云盘名单。
    pub fn set_drive(&self, listing: Option<DriveListing>) {
        self.update(|view| view.drive = listing);
    }

    pub fn remember_drive(
        &self,
        listing: DriveListing,
        epoch: u64,
        cancel: &CancellationToken,
    ) -> bool {
        let mut applied = false;
        self.update(|view| {
            if !cancel.is_cancelled() && *self.session_changes().borrow() == epoch {
                view.drive = Some(listing);
                applied = true;
            }
        });
        applied
    }

    pub fn set_drive_tree(&self, listing: Option<assemble_protocol::drive_tree::Listing>) {
        self.update(|view| view.drive_tree = listing);
    }

    pub fn remember_drive_trash(
        &self,
        listing: assemble_protocol::drive_trash::Listing,
        epoch: u64,
        cancel: &CancellationToken,
    ) -> bool {
        let mut applied = false;
        self.update(|view| {
            if !cancel.is_cancelled() && *self.session_changes().borrow() == epoch {
                view.drive_trash = Some(listing);
                applied = true;
            }
        });
        applied
    }

    /// 核对和写入持同一把视图锁：退出清空之后，迟到结果不能重新写回旧目录。
    pub fn remember_drive_tree(
        &self,
        listing: assemble_protocol::drive_tree::Listing,
        epoch: u64,
        cancel: &CancellationToken,
    ) -> bool {
        let mut applied = false;
        self.update(|view| {
            if !cancel.is_cancelled() && *self.session_changes().borrow() == epoch {
                view.drive_tree = Some(listing);
                applied = true;
            }
        });
        applied
    }

    /// 换上一份日程名单；传 `None` 清掉（没登录的时候）。
    pub fn set_planner(&self, planner: Option<Planner>) {
        self.update(|view| {
            if planner.is_none() {
                view.planner_sync = crate::planner::sync::Sync::default();
            }
            view.planner = planner;
            // 要定位的那一条已经不在未读名单里了：不再定位。
            if view.planner_focus.as_ref().is_some_and(|focus| {
                !view
                    .planner
                    .as_ref()
                    .is_some_and(|planner| planner.notifications.iter().any(|n| &n.id == focus))
            }) {
                view.planner_focus = None;
            }
        });
    }

    pub(crate) fn planner_session(&self) -> Option<crate::planner::Session> {
        if !self.client.has_bearer() {
            return None;
        }
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        Some(crate::planner::Session {
            epoch: *self.session_epoch.borrow(),
            cancel: self
                .session_cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            device_id: view.session.device_id()?.to_owned(),
        })
    }

    /// 会话复核、协调状态与名单在同一把视图锁内更新；通知和 emit 都在锁外。
    fn planner_edit<T>(
        &self,
        session: &crate::planner::Session,
        allow_cancelled: bool,
        change: impl FnOnce(&mut View) -> T,
    ) -> Option<T> {
        let (result, changed) = revise(&self.view, |view| {
            if self.planner_owner_matches(view, session, allow_cancelled) {
                Some(change(view))
            } else {
                None
            }
        });
        if changed {
            self.publish_current();
        }
        result
    }

    pub(crate) fn planner_request(
        &self,
        session: &crate::planner::Session,
        after_change: bool,
    ) -> Option<crate::planner::sync::Started> {
        self.planner_edit(session, false, |view| {
            view.planner_sync.request(after_change)
        })
    }

    pub(crate) fn planner_invalidated(
        &self,
        session: &crate::planner::Session,
    ) -> Option<crate::planner::sync::Started> {
        self.planner_edit(session, false, |view| view.planner_sync.invalidate())
    }

    pub(crate) fn planner_current(&self, session: &crate::planner::Session) -> bool {
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        self.planner_owner_matches(&view, session, false)
    }

    fn planner_owner_matches(
        &self,
        view: &View,
        session: &crate::planner::Session,
        allow_cancelled: bool,
    ) -> bool {
        (allow_cancelled || !session.cancel.is_cancelled())
            && *self.session_epoch.borrow() == session.epoch
            && view.session.device_id() == Some(session.device_id.as_str())
    }

    pub(crate) fn planner_settings<T>(
        &self,
        session: &crate::planner::Session,
        change: impl FnOnce(&mut Settings) -> T,
    ) -> Option<T> {
        self.planner_edit(session, false, |_| {
            let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
            change(&mut settings)
        })
    }

    pub(crate) fn planner_finished(
        &self,
        session: &crate::planner::Session,
        request: crate::planner::sync::Request,
        result: Result<Planner, assemble_client::ClientError>,
        now: Timestamp,
    ) -> Option<crate::planner::sync::Finished> {
        self.planner_edit(session, true, |view| {
            let result = if session.cancel.is_cancelled() {
                Err(assemble_client::ClientError::Cancelled)
            } else {
                result
            };
            let finished = view.planner_sync.finish(request, result, now)?;
            if let Some(planner) = &finished.applied {
                Self::apply_planner(view, planner.clone());
            }
            Some(finished)
        })
        .flatten()
    }

    fn apply_planner(view: &mut View, planner: Planner) {
        if view.planner_focus.as_ref().is_some_and(|focus| {
            !planner
                .notifications
                .iter()
                .any(|notification| &notification.id == focus)
        }) {
            view.planner_focus = None;
        }
        view.planner = Some(planner);
    }

    /// 改一份本机设置，返回改动函数给出的东西。
    pub fn edit_settings<T>(&self, change: impl FnOnce(&mut Settings) -> T) -> T {
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut settings)
    }

    /// 这台电脑到点时要不要弹提醒，连同设置一起改。
    pub fn set_planner_muted(&self, muted: bool) {
        self.edit_settings(|settings| settings.planner_muted = muted);
        self.update(|view| view.planner_muted = muted);
    }

    /// 给一条日程通知登记 `handle`：点开它时找得回是哪一条。
    pub(crate) fn track_notification(
        &self,
        session: &crate::planner::Session,
        handle: i32,
        notification_id: &str,
    ) -> bool {
        self.planner_edit(session, false, |view| {
            view.planner_handles
                .push((handle, notification_id.to_owned()));
            // 留最近的就够了：通知中心里的旧通知早就没了。
            if view.planner_handles.len() > 200 {
                let excess = view.planner_handles.len() - 200;
                view.planner_handles.drain(..excess);
            }
        })
        .is_some()
    }

    /// 某条系统通知对应哪一条日程通知；不是日程的通知（比如"收到文件"）为 `None`。
    pub fn notification_for_handle(&self, handle: i32) -> Option<String> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .planner_handles
            .iter()
            .find(|(tracked, _)| *tracked == handle)
            .map(|(_, id)| id.clone())
    }

    /// 现在要摆出哪张新建表单；传 `None` 收起。
    pub fn set_planner_compose(&self, compose: Option<Compose>) {
        self.update(|view| view.planner_compose = compose);
    }

    /// 点开了一条通知：主窗口要定位到它。传 `None` 取消定位。
    pub fn set_planner_focus(&self, notification_id: Option<String>) {
        self.update(|view| view.planner_focus = notification_id);
    }

    /// 一条日程或提醒到点了，告诉用户。
    pub(crate) fn notify_reminder(
        &self,
        session: &crate::planner::Session,
        handle: i32,
        title: &str,
        body: &str,
    ) {
        if self.planner_current(session) {
            self.notifier.reminder(handle, title, body);
        }
    }

    /// 云盘名单上的一个文件；名单上没有时为 `None`。
    pub fn drive_file(&self, id: &str) -> Option<DriveFile> {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drive
            .as_ref()?
            .items
            .iter()
            .find(|file| file.id == id)
            .cloned()
    }

    /// 把挑好的文件发往某处（不经过草稿）。返回每一条记录的标识。
    pub fn queue_files(&self, destination: Destination, files: Vec<OutgoingFile>) -> Vec<String> {
        let ids = self.registry(|registry| registry.queue(destination, files));
        self.transfers_changed.notify_one();
        ids
    }

    /// 用户挑好了要发的文件。
    pub fn set_draft(&self, files: Vec<OutgoingFile>) {
        self.registry(|registry| registry.set_draft(files));
    }

    /// 文件读取可能跨过退出或换账户：核对与追加在同一锁内完成。
    pub fn append_draft_for(&self, device_id: &str, files: Vec<OutgoingFile>) -> bool {
        self.registry_view(|view| {
            if view.session.device_id() != Some(device_id) {
                return false;
            }
            view.registry.append_draft(files);
            true
        })
    }

    pub fn has_draft(&self) -> bool {
        self.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .draft_id()
            .is_some()
    }

    /// 发送面板关掉了：挑好的文件不再留着。
    pub fn drop_draft(&self) {
        self.registry(Registry::drop_draft);
    }

    /// 把草稿里的文件发往某处：一台设备，或者云盘。返回每一条记录的标识。
    #[cfg(test)]
    pub fn queue_draft(&self, destination: Destination) -> Vec<String> {
        let ids = self.registry(|registry| registry.queue_draft(destination));
        self.transfers_changed.notify_one();
        ids
    }

    /// 比较用户确认的标识与消费草稿不能分开加锁，追加新文件会使旧确认失效。
    pub fn queue_visible_draft(
        &self,
        destination: Destination,
        draft_id: &str,
    ) -> Result<Vec<String>, DraftQueueError> {
        let result = self.registry_view(|view| {
            let current = view.registry.draft_id().ok_or(DraftQueueError::Missing)?;
            if current != draft_id {
                return Err(DraftQueueError::Changed);
            }
            Ok(view.registry.queue_draft(destination))
        });
        if result.is_ok() {
            self.transfers_changed.notify_one();
        }
        result
    }

    /// 排队去云盘里取一个文件回来。
    pub fn fetch_from_drive(&self, file: &DriveFile) -> String {
        let id = self.registry(|registry| registry.fetch_from_drive(file));
        self.transfers_changed.notify_one();
        id
    }

    /// 服务端收下了文件，正在等对方接收。返回 `true` 表示文件得去服务端撤回。
    #[cfg(test)]
    pub fn send_uploaded(&self, id: &str, send: &SendRecord) -> bool {
        self.registry(|registry| registry.send_uploaded(id, send)) == Updated::Withdraw
    }

    /// 再发一次。只有"文件根本没到服务端"的失败才能重发。
    pub fn retry_failed_send(&self, id: &str) -> bool {
        let retried = self.registry(|registry| registry.retry_failed_send(id, Instant::now()));
        self.transfers_changed.notify_one();
        retried
    }

    /// 用户要取消一条传输。
    pub fn cancel_transfer(&self, id: &str) -> Cancellation {
        let outcome = self.registry(|registry| registry.cancel(id));
        self.transfers_changed.notify_one();
        outcome
    }

    /// 给下一条系统通知用的标识。用完就加一，不会与还在通知中心里的那条重复。
    pub fn fresh_handle(&self) -> i32 {
        self.next_handle.fetch_add(1, Ordering::Relaxed)
    }

    /// 文件收到了，告诉用户。文件这时已经登记好，点通知时找得回它。
    pub fn notify_received(&self, handle: i32, peer: &str, file_name: &str, fell_back: bool) {
        self.notifier.received(handle, peer, file_name, fell_back);
    }

    // ---- 钥匙串 ----

    pub(crate) fn secret_store(&self) -> Option<Arc<dyn SecretStore>> {
        self.secrets.clone()
    }

    /// 取出保存过的会话；没有保存过时为 `None`。
    pub fn stored_session(&self) -> Result<Option<Stored>, SessionStoreError> {
        let Some(secrets) = &self.secrets else {
            return Err(SessionStoreError::Unavailable);
        };
        let Some(secret) = secrets
            .get(&self.stored_session_key)
            .map_err(|_| SessionStoreError::Rejected)?
        else {
            return Ok(None);
        };
        let document: StoredSession =
            serde_json::from_str(secret.expose()).map_err(|_| SessionStoreError::Unreadable)?;
        Ok(Some(Stored {
            token: SecretString::new(document.token),
            account: document.account,
            device: document.device,
        }))
    }

    pub fn store_session(&self, session: &Stored) -> Result<(), SessionStoreError> {
        let secrets = self
            .secrets
            .as_ref()
            .ok_or(SessionStoreError::Unavailable)?;
        let document = StoredSession {
            token: session.token.expose().to_owned(),
            account: session.account.clone(),
            device: session.device.clone(),
        };
        let encoded = SecretString::new(
            serde_json::to_string(&document).map_err(|_| SessionStoreError::Rejected)?,
        );
        secrets
            .put(&self.stored_session_key, &encoded)
            .map_err(|_| SessionStoreError::Rejected)
    }

    pub fn clear_stored_session(&self) -> Result<(), SessionStoreError> {
        let secrets = self
            .secrets
            .as_ref()
            .ok_or(SessionStoreError::Unavailable)?;
        secrets
            .delete(&self.stored_session_key)
            .map_err(|_| SessionStoreError::Rejected)
    }
}

/// 一个正在进行的传输：离开作用域时就不再跟踪它。
pub struct TrackedTransfer<'a, R: tauri::Runtime> {
    state: &'a AppState<R>,
    id: String,
}

impl<R: tauri::Runtime> Drop for TrackedTransfer<'_, R> {
    fn drop(&mut self) {
        self.state
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(tracked, _)| tracked != &self.id);
    }
}

/// 改动状态：返回业务结果与是否变化；这里不提前克隆一份可能迟到的快照。
///
/// 业务锁释放之后才进入发布队列，避免发布与传输持久化之间形成相反的锁顺序。
/// 真正轮到发布时重读当前状态，不能为此前捕获的旧账户内容分配一个更大的序号。
fn revise<T>(view: &Mutex<View>, change: impl FnOnce(&mut View) -> T) -> (T, bool) {
    let mut view = view.lock().unwrap_or_else(PoisonError::into_inner);
    let before = view.clone();
    let result = change(&mut view);
    (result, *view != before)
}

/// 开机启动在系统里的实际状态。
/// 自动更新现在的样子。
pub fn update_view<R: tauri::Runtime>(app: &AppHandle<R>) -> UpdateView {
    app.state::<AppState<R>>().update_view()
}

pub fn launch_state<R: tauri::Runtime>(app: &AppHandle<R>) -> LaunchState {
    if !launch_at_login_supported() {
        return LaunchState::Unsupported;
    }
    match app.autolaunch().is_enabled() {
        Ok(true) => LaunchState::Enabled,
        Ok(false) => LaunchState::Disabled,
        // macOS 上等待用户批准时读不到明确状态；这不代表已启用。
        Err(_) => LaunchState::Unknown,
    }
}

/// 只有打包后的正式运行才登记开机启动；开发运行不写系统登录项。
pub fn launch_at_login_supported() -> bool {
    !cfg!(debug_assertions)
}

/// 显示主窗口：还原、显示并聚焦。
pub fn show_main<R: tauri::Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        tracing::warn!("the main window is missing");
        return;
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

#[cfg(test)]
mod tests {
    use assemble_protocol::primitives::{Platform, Timestamp};

    use super::*;

    /// 与 TypeScript 侧共用的状态样本：`apps/desktop/contract/snapshots.json`。
    const SAMPLES: &str = include_str!("../../contract/snapshots.json");

    fn device(id: &str, name: &str, online: bool) -> DeviceView {
        DeviceView {
            id: id.into(),
            name: name.into(),
            platform: "macos".into(),
            online,
        }
    }

    #[test]
    fn draft_appends_require_the_owner_and_queuing_requires_the_visible_version() {
        struct Quiet;
        impl Notifier for Quiet {
            fn received(&self, _: i32, _: &str, _: &str, _: bool) {}
            fn reminder(&self, _: i32, _: &str, _: &str) {}
        }
        let app = tauri::test::mock_app();
        let state = AppState::new(
            app.handle().clone(),
            Client::new(ServerOrigin::development()).unwrap(),
            None,
            Settings::default(),
            std::env::temp_dir().join("assemble-draft-test-downloads"),
            Arc::new(Quiet),
        );
        app.manage(state);
        let state = app.state::<AppState<tauri::test::MockRuntime>>();
        let signed_in = |id: &str| SessionView::SignedIn {
            account: AccountView {
                id: "draft-test-account".into(),
                username: "draft-test".into(),
                display_name: "Draft test".into(),
                email: None,
                avatar_url: None,
            },
            device: device(id, "Draft test", true),
        };
        let file = |name: &str| OutgoingFile {
            path: std::env::temp_dir().join(name),
            size: 1,
            sha256: "a".repeat(64),
        };
        assert!(!state.append_draft_for("first-device", vec![file("first.txt")]));
        assert!(!state.has_draft());
        state.set_session(signed_in("first-device"));
        assert!(state.append_draft_for("first-device", vec![file("first.txt")]));
        let first_id = state.snapshot().draft.unwrap().id;
        assert!(state.append_draft_for("first-device", vec![file("second.txt")]));
        let merged = state.snapshot().draft.unwrap();
        assert_ne!(merged.id, first_id);
        assert_eq!(merged.files.len(), 2);
        assert_eq!(
            state.queue_visible_draft(Destination::Drive, &first_id),
            Err(DraftQueueError::Changed)
        );
        assert_eq!(state.snapshot().transfers, Vec::<TransferView>::new());
        assert!(state.append_draft_for("first-device", vec![file("second.txt")]));
        assert_eq!(state.snapshot().draft.unwrap().id, merged.id);
        assert_eq!(
            state
                .queue_visible_draft(Destination::Drive, &merged.id)
                .unwrap()
                .len(),
            2
        );
        assert!(!state.has_draft());
        assert_eq!(
            state.queue_visible_draft(Destination::Drive, &merged.id),
            Err(DraftQueueError::Missing)
        );
        state.set_session(signed_in("other-device"));
        assert!(!state.append_draft_for("first-device", vec![file("late.txt")]));
        assert!(!state.has_draft());
        let mut next_account = signed_in("next-account-device");
        if let SessionView::SignedIn { account, .. } = &mut next_account {
            account.id = "next-draft-test-account".into();
        }
        state.set_session(next_account);
        assert!(state.append_draft_for("next-account-device", vec![file("new-account.txt")]));
        assert_ne!(state.snapshot().draft.unwrap().id, first_id);
        assert_eq!(
            state.queue_visible_draft(Destination::Drive, &first_id),
            Err(DraftQueueError::Changed)
        );
        assert!(state.has_draft());
    }

    #[test]
    fn every_contract_sample_round_trips_through_the_snapshot_type() {
        let expected: serde_json::Value = serde_json::from_str(SAMPLES).unwrap();
        let snapshots: Vec<Snapshot> = serde_json::from_value(expected.clone()).unwrap();
        let actual = serde_json::to_value(&snapshots).unwrap();
        assert_eq!(
            actual, expected,
            "the shell and the interface disagree about the state shape"
        );
    }

    #[test]
    fn the_snapshot_never_carries_credentials() {
        for forbidden in ["token", "Bearer", "password", "cookie", "/Users/"] {
            assert!(
                !SAMPLES.contains(forbidden),
                "{forbidden} must not appear in samples"
            );
        }
    }

    #[test]
    fn only_a_signed_in_session_has_a_device_id() {
        assert_eq!(SessionView::SignedOut.device_id(), None);
        assert_eq!(SessionView::SigningIn.device_id(), None);
        let signed_in = SessionView::SignedIn {
            account: AccountView {
                id: "a1".into(),
                username: "example".into(),
                display_name: "Example".into(),
                email: None,
                avatar_url: None,
            },
            device: device("d1", "Mac", true),
        };
        assert_eq!(signed_in.device_id(), Some("d1"));
    }

    #[test]
    fn the_initial_view_is_signed_out_with_nothing_else() {
        let local = ServerOrigin::development();
        let view = View::initial(&local);
        assert_eq!(view.session, SessionView::SignedOut);
        assert!(view.devices.is_empty() && view.notice.is_none());
        assert_eq!(view.service.stream, StreamState::Off);
        assert_eq!(view.service.reachable, None);
        assert_eq!(view.service.target, ServiceTarget::Development);
        let production =
            ServerOrigin::parse("https://assemble.example").expect("a valid production origin");
        assert_eq!(
            View::initial(&production).service.target,
            ServiceTarget::Production
        );
        // 开机启动只在打包后的正式运行里提供；测试运行在调试构建里。
        assert!(!launch_at_login_supported());
    }

    #[test]
    fn revising_only_reports_changes_and_releases_the_view_lock() {
        let view = Mutex::new(View::initial(&ServerOrigin::development()));

        // 没有变化：不惊动界面。
        assert!(!revise(&view, |_| {}).1);
        assert!(!revise(&view, |v| v.notice = None).1);

        // 改动函数的结果原样交回，快照在它之后。
        let (devices, changed) = revise(&view, |v| v.devices.len());
        assert_eq!(devices, 0);
        assert!(!changed);

        assert!(revise(&view, |v| v.notice = Some(Notice::info("你好"))).1);
        assert_eq!(view.lock().unwrap().notice, Some(Notice::info("你好")));
        // 改完之后锁是放开的：同一个线程马上还能再读、再改。
        assert!(revise(&view, |v| v.devices.push(device("d1", "Mac", true))).1);
        assert_eq!(
            view.lock()
                .unwrap()
                .snapshot(LaunchState::Enabled)
                .devices
                .len(),
            1
        );
        // 换回原值也算一次变化：界面得看到它被撤回了。
        assert!(revise(&view, |v| v.notice = None).1);
    }

    #[test]
    fn mac_receive_locations_keep_the_existing_abbreviation() {
        use std::path::Path;

        let downloads = Path::new("/Users/example/Downloads");
        let default = ReceiveView::for_platform(None, downloads, false);
        assert_eq!(default.custom_folder, None);
        assert_eq!(default.display_path, None);
        let custom =
            ReceiveView::for_platform(Some(Path::new("/Users/example/工作资料")), downloads, false);
        assert_eq!(custom.custom_folder, Some("工作资料".to_owned()));
        assert_eq!(custom.display_path, None);
        assert_eq!(
            ReceiveView::for_platform(Some(Path::new("/")), downloads, false).custom_folder,
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_receive_locations_use_the_system_downloads_or_selected_directory() {
        use std::path::Path;

        let downloads = Path::new(r"D:\系统下载");
        assert_eq!(
            ReceiveView::for_folder(None, downloads)
                .display_path
                .as_deref(),
            Some(r"D:\系统下载\Assemble")
        );
        let custom = ReceiveView::for_folder(Some(Path::new(r"\\?\E:\工作资料\收件")), downloads);
        assert_eq!(custom.custom_folder.as_deref(), Some("收件"));
        assert_eq!(custom.display_path.as_deref(), Some(r"E:\工作资料\收件"));
    }

    #[test]
    fn receive_path_text_preserves_drive_and_network_locations() {
        use std::path::Path;

        for (path, expected) in [
            (
                r"C:\Users\example\Downloads\Assemble",
                r"C:\Users\example\Downloads\Assemble",
            ),
            (r"\\?\D:\工作资料", r"D:\工作资料"),
            (r"\\?\UNC\server\share\收件", r"\\server\share\收件"),
            (r"\\server\share\收件", r"\\server\share\收件"),
            (r"\\?\C:\", r"C:\"),
        ] {
            assert_eq!(receive_path_text(Path::new(path)), expected);
        }
    }

    #[test]
    fn device_views_carry_the_online_flag_and_the_servers_platform_spelling() {
        let device = Device {
            id: "d1".into(),
            name: "工作电脑".into(),
            platform: Platform::Windows,
            online: true,
            last_seen_at: None,
            created_at: Timestamp::now(),
        };
        let view = DeviceView::from(&device);
        assert!(view.online);
        assert_eq!(view.platform, "windows");
        assert_eq!(serde_json::to_value(&view).unwrap()["platform"], "windows");
    }
}
