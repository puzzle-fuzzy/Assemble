//! 网页访客使用独立短期目录，不创建账户，也不能使用桌面或账户任务的标识。
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use assemble_protocol::downloads::{DownloadInput, DownloadKind, DownloadPhase, DownloadPreview};
use assemble_protocol::primitives::{Timestamp, to_hex};
use assemble_protocol::web_downloads::{Start, Task, View};
use assemble_store::json::{read_json, write_private_json};
use assemble_store::secret::SecretString;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OnceCell, Semaphore};

use crate::{CompletedFile, DownloadError, DownloadManager, MediaTools, Result, hosted};

pub const SESSION_SECONDS: i64 = 24 * 60 * 60;
const MAX_SESSIONS: usize = 128;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Lease {
    expires_at: Timestamp,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    input: Start,
    id: String,
}

pub struct Grant {
    pub credential: SecretString,
    pub session: Arc<Session>,
}

pub struct Session {
    closed: AtomicBool,
    root: PathBuf,
    expires_at: Timestamp,
    manager: Arc<DownloadManager>,
    requests: Mutex<HashMap<String, Receipt>>,
    operation: Mutex<()>,
    changed: tokio::sync::watch::Sender<u64>,
}

impl Session {
    fn open(root: PathBuf, lease: Lease, service: &hosted::Service) -> Result<Arc<Self>> {
        std::fs::create_dir_all(root.join("files")).map_err(|_| DownloadError::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| DownloadError::Storage)?;
        }
        let (changed, _) = tokio::sync::watch::channel(0_u64);
        let notify = changed.clone();
        let manager = DownloadManager::open_web(
            root.join("downloads.json"),
            root.join("files"),
            MediaTools::discover(),
            service,
            move |_| {
                notify.send_modify(|revision| *revision = revision.saturating_add(1));
            },
        )?;
        let requests = read_json(&root.join("requests.json"))
            .map_err(|_| DownloadError::Storage)?
            .unwrap_or_default();
        Ok(Arc::new(Self {
            closed: AtomicBool::new(false),
            root,
            expires_at: lease.expires_at,
            manager,
            requests: Mutex::new(requests),
            operation: Mutex::new(()),
            changed,
        }))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
    async fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.changed
            .send_modify(|revision| *revision = revision.saturating_add(1));
        self.manager.shutdown().await;
    }
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changed.subscribe()
    }
    pub fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
    fn ready(&self) -> Result<()> {
        if self.is_closed() || self.expires_at <= Timestamp::now() {
            Err(DownloadError::Expired)
        } else {
            Ok(())
        }
    }

    pub async fn view(&self) -> Result<View> {
        self.ready()?;
        let state = self.manager.view();
        let mut tasks = Vec::new();
        for mut download in state.tasks {
            let files = if download.phase == DownloadPhase::Completed {
                match self.manager.completed_files(&download.id).await {
                    Ok(files) => files.into_iter().map(|file| file.file).collect(),
                    Err(error) => {
                        download.error_code = Some(error.code().into());
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            tasks.push(Task { download, files });
        }
        Ok(View {
            expires_at: self.expires_at,
            tools_available: state.tools_available,
            tasks,
        })
    }

    pub async fn prepare(&self, input: DownloadInput) -> Result<DownloadPreview> {
        self.ready()?;
        if !matches!(
            input.kind,
            DownloadKind::Hls
                | DownloadKind::Bilibili
                | DownloadKind::Douyin
                | DownloadKind::Magnet
        ) || input.magnet_network.is_some()
        {
            return Err(DownloadError::InvalidSource);
        }
        self.manager.prepare(input).await
    }

    pub async fn start(&self, request: Start) -> Result<String> {
        self.ready()?;
        if !valid_id(&request.request_id) {
            return Err(DownloadError::InvalidSource);
        }
        let _operation = self.operation.lock().await;
        let mut requests = self.requests.lock().await;
        if let Some(receipt) = requests.get(&request.request_id) {
            if receipt.input != request {
                return Err(DownloadError::InvalidSource);
            }
            write_private_json(&self.root.join("requests.json"), &*requests)
                .map_err(|_| DownloadError::Storage)?;
            return Ok(receipt.id.clone());
        }
        if requests.len() >= 100 {
            return Err(DownloadError::Busy);
        }
        let id = self
            .manager
            .start_selected(&request.preview_id, &request.variant_id, &request.file_ids)
            .await?;
        requests.insert(
            request.request_id.clone(),
            Receipt {
                input: request,
                id: id.clone(),
            },
        );
        write_private_json(&self.root.join("requests.json"), &*requests)
            .map_err(|_| DownloadError::Storage)?;
        Ok(id)
    }

    pub async fn action(&self, id: &str, action: &str) -> Result<()> {
        self.ready()?;
        if !self.manager.view().tasks.iter().any(|task| task.id == id) {
            return Err(DownloadError::Expired);
        }
        let _operation = self.operation.lock().await;
        match action {
            "pause" => self.manager.pause(id).await,
            "resume" => self.manager.resume(id).await,
            "cancel" => self.manager.cancel_selected(id).await,
            "retry" => self.manager.retry_selected(id).await,
            _ => Err(DownloadError::InvalidSource),
        }
    }

    pub async fn file(&self, id: &str, file_id: u32) -> Result<CompletedFile> {
        self.ready()?;
        let file = self
            .manager
            .completed_files(id)
            .await?
            .into_iter()
            .find(|item| item.file.id == file_id)
            .ok_or(DownloadError::Expired)?;
        let root = tokio::fs::canonicalize(&self.root)
            .await
            .map_err(|_| DownloadError::Storage)?;
        let path = tokio::fs::canonicalize(&file.path)
            .await
            .map_err(|_| DownloadError::Storage)?;
        if !path.starts_with(root) {
            return Err(DownloadError::Storage);
        }
        Ok(file)
    }
}

pub struct Runtime {
    closed: AtomicBool,
    root: PathBuf,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    service: OnceCell<Arc<hosted::Service>>,
    preparing: Semaphore,
    admission: Mutex<()>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebDownloads")
    }
}

fn valid_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn digest(value: &str) -> Result<String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DownloadError::Expired);
    }
    Ok(to_hex(&Sha256::digest(value.as_bytes())))
}

impl Runtime {
    pub fn new(root: PathBuf) -> Self {
        Self {
            closed: AtomicBool::new(false),
            root,
            sessions: Mutex::new(HashMap::new()),
            service: OnceCell::new(),
            preparing: Semaphore::new(2),
            admission: Mutex::new(()),
        }
    }

    async fn service(&self) -> Result<&Arc<hosted::Service>> {
        self.service
            .get_or_try_init(|| hosted::Service::open(self.root.join("network")))
            .await
    }

    pub async fn create(&self) -> Result<Grant> {
        let _admission = self.admission.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(DownloadError::Cancelled);
        }
        self.sweep().await?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|_| DownloadError::Storage)?;
        let mut entries = tokio::fs::read_dir(&self.root)
            .await
            .map_err(|_| DownloadError::Storage)?;
        let mut count = 0;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| DownloadError::Storage)?
        {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.len() == 64)
            {
                count += 1;
            }
        }
        if count >= MAX_SESSIONS {
            return Err(DownloadError::Busy);
        }
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| DownloadError::Storage)?;
        let credential = SecretString::new(to_hex(&bytes));
        let key = digest(credential.expose())?;
        let root = self.root.join(&key);
        tokio::fs::create_dir(&root)
            .await
            .map_err(|_| DownloadError::Storage)?;
        let lease = Lease {
            expires_at: Timestamp::from_millis(
                Timestamp::now().as_millis() + SESSION_SECONDS * 1000,
            )
            .ok_or(DownloadError::Storage)?,
        };
        write_private_json(&root.join("lease.json"), &lease).map_err(|_| DownloadError::Storage)?;
        let session = Session::open(root, lease, self.service().await?)?;
        self.sessions.lock().await.insert(key, Arc::clone(&session));
        Ok(Grant {
            credential,
            session,
        })
    }

    pub async fn session(&self, credential: &str) -> Result<Arc<Session>> {
        let key = digest(credential)?;
        let mut sessions = self.sessions.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(DownloadError::Cancelled);
        }
        if let Some(session) = sessions.get(&key) {
            session.ready()?;
            return Ok(Arc::clone(session));
        }
        let root = self.root.join(&key);
        let lease: Lease = read_json(&root.join("lease.json"))
            .map_err(|_| DownloadError::Storage)?
            .ok_or(DownloadError::Expired)?;
        if lease.expires_at <= Timestamp::now() {
            return Err(DownloadError::Expired);
        }
        let session = Session::open(root, lease, self.service().await?)?;
        sessions.insert(key, Arc::clone(&session));
        Ok(session)
    }

    pub async fn prepare(
        &self,
        session: &Session,
        input: DownloadInput,
    ) -> Result<DownloadPreview> {
        let _slot = self
            .preparing
            .try_acquire()
            .map_err(|_| DownloadError::Busy)?;
        session.prepare(input).await
    }

    /// 只回收本模块随机摘要目录；不跟随链接，也不覆盖损坏的账本。
    pub async fn sweep(&self) -> Result<()> {
        let Ok(mut entries) = tokio::fs::read_dir(&self.root).await else {
            return Ok(());
        };
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| DownloadError::Storage)?
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.len() != 64
                || !name.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !entry
                    .file_type()
                    .await
                    .map_err(|_| DownloadError::Storage)?
                    .is_dir()
            {
                continue;
            }
            let Some(lease) = read_json::<Lease>(&entry.path().join("lease.json"))
                .ok()
                .flatten()
            else {
                continue;
            };
            if lease.expires_at > Timestamp::now() {
                continue;
            }
            let session = self.sessions.lock().await.remove(&name);
            if let Some(session) = session {
                session.close().await;
            }
            tokio::fs::remove_dir_all(entry.path())
                .await
                .map_err(|_| DownloadError::Storage)?;
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        let _admission = self.admission.lock().await;
        for session in self.sessions.lock().await.values() {
            session.close().await;
        }
        if let Some(service) = self.service.get() {
            service.shutdown().await;
        }
    }

    /// 测试样本的来源由原生验收程序传入，网络请求不能配置这个例外。
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn for_test_origin(root: PathBuf, origin: String) -> Self {
        let runtime = Self::new(root);
        let _ = runtime.service.set(hosted::Service::for_test_web(origin));
        runtime
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn for_test(root: PathBuf) -> Self {
        let runtime = Self::new(root);
        let _ = runtime.service.set(hosted::Service::for_test(Vec::new()));
        runtime
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn shutdown_wakes_event_readers_and_rejects_late_work() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::for_test(dir.path().to_owned());
        let grant = runtime.create().await.unwrap();
        let reader = grant.session.changes();
        runtime.shutdown().await;
        assert!(reader.has_changed().unwrap());
        assert!(grant.session.is_closed());
        assert!(grant.session.view().await.is_err());
        assert!(runtime.create().await.is_err());
        assert!(runtime.session(grant.credential.expose()).await.is_err());
    }

    fn completed(root: &std::path::Path, id: &str, name: &str, bytes: &[u8]) {
        let path = root.join("files").join(name);
        std::fs::write(&path, bytes).unwrap();
        write_private_json(&root.join("downloads.json"), &json!({
            "folder": root.join("files"), "records": [{ "path": path,
                "sha256": to_hex(&Sha256::digest(bytes)), "view": {
                    "id":id,"kind":"hls","title":name,"fileName":name,"sourceHost":"example.test",
                    "phase":"completed","receivedBytes":bytes.len(),"totalBytes":bytes.len(),
                    "completedSegments":1,"totalSegments":1,"bytesPerSecond":0,"mediaSeconds":null,
                    "durationSeconds":1,"errorCode":null,"retryable":false,"createdAt":"2026-12-11T01:00:00Z"
                }
            }]
        })).unwrap();
    }

    #[tokio::test]
    async fn browser_lease_survives_restart_and_never_exposes_another_browser_or_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::for_test(dir.path().to_owned());
        let first = runtime.create().await.unwrap();
        let other = runtime.create().await.unwrap();
        let key = digest(first.credential.expose()).unwrap();
        let root = dir.path().join(key);
        let id = "a".repeat(32);
        let payload = b"verified anonymous download";
        runtime.shutdown().await;
        completed(&root, &id, "资料（样例）.mp4", payload);
        let restored = Runtime::for_test(dir.path().to_owned());
        let owner = restored.session(first.credential.expose()).await.unwrap();
        let view = owner.view().await.unwrap();
        assert_eq!(view.tasks.len(), 1);
        assert_eq!(view.tasks[0].files[0].name, "资料（样例）.mp4");
        let raw = serde_json::to_string(&view).unwrap();
        assert!(!raw.contains(root.to_str().unwrap()));
        assert!(!raw.contains(first.credential.expose()));
        let file = owner.file(&id, 0).await.unwrap();
        assert_eq!(tokio::fs::read(file.path).await.unwrap(), payload);
        let other = restored.session(other.credential.expose()).await.unwrap();
        assert!(other.view().await.unwrap().tasks.is_empty());
        assert!(matches!(
            other.file(&id, 0).await,
            Err(DownloadError::Expired)
        ));
        assert!(matches!(
            other.action(&id, "cancel").await,
            Err(DownloadError::Expired)
        ));
        assert!(restored.session("not-a-credential").await.is_err());
        restored.shutdown().await;
    }

    #[tokio::test]
    async fn expiry_reclaims_only_owned_directories_and_preserves_unreadable_records() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::for_test(dir.path().to_owned());
        let grant = runtime.create().await.unwrap();
        let key = digest(grant.credential.expose()).unwrap();
        let root = dir.path().join(key);
        write_private_json(
            &root.join("lease.json"),
            &Lease {
                expires_at: Timestamp::from_millis(1).unwrap(),
            },
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("unrelated")).unwrap();
        let corrupt = dir.path().join("f".repeat(64));
        std::fs::create_dir(&corrupt).unwrap();
        std::fs::write(corrupt.join("lease.json"), b"corrupt").unwrap();
        runtime.sweep().await.unwrap();
        assert!(!root.exists());
        assert!(dir.path().join("unrelated").exists());
        assert_eq!(
            std::fs::read(corrupt.join("lease.json")).unwrap(),
            b"corrupt"
        );
        assert!(runtime.session(grant.credential.expose()).await.is_err());
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn every_web_source_keeps_the_existing_public_network_and_credentials_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::for_test(dir.path().to_owned());
        let grant = runtime.create().await.unwrap();
        for kind in [
            DownloadKind::Hls,
            DownloadKind::Bilibili,
            DownloadKind::Douyin,
        ] {
            let result = grant
                .session
                .prepare(DownloadInput {
                    kind,
                    url: "http://127.0.0.1/private.m3u8".into(),
                    page_url: None,
                    title: None,
                    magnet_network: None,
                })
                .await;
            assert!(result.is_err());
        }
        assert!(
            grant
                .session
                .prepare(DownloadInput {
                    kind: DownloadKind::Video,
                    url: "https://example.test/video".into(),
                    page_url: None,
                    title: None,
                    magnet_network: None
                })
                .await
                .is_err()
        );
        assert!(
            serde_json::from_value::<DownloadInput>(
                json!({ "kind":"hls", "url":"https://example.test/video", "cookie":"not-allowed" })
            )
            .is_err()
        );
        runtime.shutdown().await;
    }
}
