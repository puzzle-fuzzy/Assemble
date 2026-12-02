//! 私有恢复检查点只引用受控目录内的有界分片；从不接受界面传来的路径。
use crate::{Received, choose_file_name, safe_file_name, validate_directory};
use assemble_transfer::{
    TransferError,
    hash::{Sha256Sink, digest},
    staged::StagedFile,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const CHUNK_BYTES: u64 = 1024 * 1024;
const MAX_BYTES: u64 = assemble_protocol::primitives::MAX_FILE_SIZE;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub directory: PathBuf,
    pub staging: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub parts: Vec<String>,
}

fn invalid() -> TransferError {
    TransferError::HashMismatch
}
#[cfg(windows)]
fn plain(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // 重解析点还包括目录联接，不能只检查文件符号链接。
    !metadata.file_type().is_symlink() && metadata.file_attributes() & 0x400 == 0
}

#[cfg(not(windows))]
fn plain(metadata: &std::fs::Metadata) -> bool {
    !metadata.file_type().is_symlink()
}

impl Checkpoint {
    pub fn offset(&self) -> u64 {
        (self.parts.len() as u64 * CHUNK_BYTES).min(self.size)
    }
    /// 这份文件最多有几片，由大小推出。有效性检查和清理共用它，两边不会各说各话。
    fn part_limit(&self) -> u64 {
        self.size.div_ceil(CHUNK_BYTES)
    }
    fn valid(&self) -> bool {
        self.size <= MAX_BYTES
            && self.name == safe_file_name(&self.name)
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && self
                .staging
                .strip_prefix(".assemble-resume-")
                .is_some_and(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            && self.parts.len() as u64 <= self.part_limit()
            && self
                .parts
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }
    async fn root(&self) -> Result<PathBuf, TransferError> {
        if !self.valid() {
            return Err(invalid());
        }
        let current = validate_directory(&self.directory)
            .await
            .map_err(|_| invalid())?;
        if current != self.directory {
            return Err(invalid());
        }
        let path = current.join(&self.staging);
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        if !plain(&metadata) || !metadata.is_dir() {
            return Err(invalid());
        }
        Ok(path)
    }
    pub async fn create(
        directory: &Path,
        name: &str,
        size: u64,
        sha256: &str,
    ) -> Result<Self, TransferError> {
        let directory = validate_directory(directory).await.map_err(|_| invalid())?;
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| TransferError::RandomUnavailable)?;
        let suffix = random.iter().fold(String::new(), |mut s, b| {
            use std::fmt::Write;
            let _ = write!(s, "{b:02x}");
            s
        });
        let staging = format!(".assemble-resume-{suffix}");
        let checkpoint = Self {
            name: choose_file_name(&directory, &safe_file_name(name)).await?,
            directory,
            staging,
            size,
            sha256: sha256.to_owned(),
            parts: vec![],
        };
        if !checkpoint.valid() {
            return Err(invalid());
        }
        let builder = tokio::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(checkpoint.directory.join(&checkpoint.staging))
            .await?;
        Ok(checkpoint)
    }
    async fn part(&self, root: &Path, index: usize) -> Result<Vec<u8>, TransferError> {
        let path = root.join(format!("{index}.chunk"));
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        let expected = (self.size - index as u64 * CHUNK_BYTES).min(CHUNK_BYTES);
        if !plain(&metadata) || !metadata.is_file() || metadata.len() != expected {
            return Err(invalid());
        }
        let mut file = tokio::fs::File::open(path).await?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(CHUNK_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 != expected || digest(&bytes) != self.parts[index] {
            return Err(invalid());
        }
        Ok(bytes)
    }
    /// 恢复前重新读回所有已确认片，不能信任日志中的旧摘要。
    pub async fn verify(&self) -> Result<(), TransferError> {
        let root = self.root().await?;
        for index in 0..self.parts.len() {
            self.part(&root, index).await?;
        }
        Ok(())
    }
    /// 片文件先同步，再由调用方把新的检查点持久化；响应丢失只重写未确认的片。
    pub async fn append(&mut self, bytes: &[u8]) -> Result<(), TransferError> {
        let root = self.root().await?;
        let expected = (self.size - self.offset()).min(CHUNK_BYTES);
        if expected == 0 || bytes.len() as u64 != expected {
            return Err(invalid());
        }
        let path = root.join(format!("{}.chunk", self.parts.len()));
        if let Ok(metadata) = tokio::fs::symlink_metadata(&path).await {
            if !plain(&metadata) || !metadata.is_file() {
                return Err(invalid());
            }
            tokio::fs::remove_file(&path).await?;
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(path).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        self.parts.push(digest(bytes));
        Ok(())
    }
    /// 只发布完整核验的内容。重启发生在发布后、日志提交前时，同名同内容幂等成功。
    pub async fn publish(&self) -> Result<Received, TransferError> {
        self.publish_with_cancel(&tokio_util::sync::CancellationToken::new())
            .await
    }
    pub async fn publish_with_cancel(
        &self,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Received, TransferError> {
        self.publish_observed(cancel, |_| {}).await
    }

    pub async fn publish_observed(
        &self,
        cancel: &tokio_util::sync::CancellationToken,
        mut observe: impl FnMut(assemble_transfer::download::SaveStage) + Send,
    ) -> Result<Received, TransferError> {
        if self.offset() != self.size {
            return Err(TransferError::IncompleteDownload);
        }
        observe(assemble_transfer::download::SaveStage::Verifying);
        let root = self.root().await?;
        let destination = self.directory.join(&self.name);
        let mut staged = StagedFile::create(&destination).await?;
        let mut sink = Sha256Sink::new();
        for index in 0..self.parts.len() {
            if cancel.is_cancelled() {
                return Err(TransferError::Cancelled);
            }
            let bytes = self.part(&root, index).await?;
            sink.update(&bytes);
            staged.write_all(&bytes).await?;
        }
        if sink.finish() != self.sha256 {
            return Err(invalid());
        }
        let staged = staged.seal(self.size, self.sha256.clone()).await?;
        self.root().await?;
        if cancel.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        observe(assemble_transfer::download::SaveStage::Publishing);
        staged.publish_strict().await?;
        Ok(Received {
            path: destination,
            name: self.name.clone(),
            size: self.size,
        })
    }
    /// 日志中的取消与完成只有在受控暂存清理确认后才能移除。
    pub async fn cleanup(&self) -> Result<(), TransferError> {
        let root = match self.root().await {
            Err(TransferError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        // 上限跟着文件大小走。这里曾经写死 100：那时单文件刚过 100 MB；2026-11-30 放开
        // 大小上限后漏改，超过 101 MiB 的下载清理不掉，分片留在接收位置、清理一直重试。
        // 追加时先落盘、后记账，最后一片之后最多还能有一片没记账的，序号仍小于这个上限。
        let limit = usize::try_from(self.part_limit()).unwrap_or(usize::MAX);
        // 先完整核验，再流式删除，避免越界片出现较晚时已经删掉其他片；两轮不保存路径名单。
        // 删除轮仍重验链接与文件类型。此处只保证输入核验失败不删除，普通 I/O 错误不回滚；
        // 外部并发修改目录也不在原子性保证内。
        for removing in [false, true] {
            let mut entries = tokio::fs::read_dir(&root).await?;
            while let Some(entry) = entries.next_entry().await? {
                let name = entry.file_name();
                let Some(index) = name
                    .to_str()
                    .and_then(|s| s.strip_suffix(".chunk"))
                    .and_then(|s| s.parse::<usize>().ok())
                else {
                    return Err(invalid());
                };
                let metadata = tokio::fs::symlink_metadata(entry.path()).await?;
                if index >= limit || !plain(&metadata) || !metadata.is_file() {
                    return Err(invalid());
                }
                if removing {
                    tokio::fs::remove_file(entry.path()).await?;
                }
            }
        }
        tokio::fs::remove_dir(root).await?;
        Ok(())
    }
}

/// 启动时只回收本命名空间中超过一天且未被任何账户日志引用的目录。
pub async fn sweep(
    directory: &Path,
    protected: &[(PathBuf, String)],
) -> Result<u32, TransferError> {
    sweep_older_than(directory, protected, std::time::Duration::from_hours(24)).await
}

/// 最小年龄拆出来是给测试用的：改文件的修改时间在各平台上做法不一样，测试传零。
async fn sweep_older_than(
    directory: &Path,
    protected: &[(PathBuf, String)],
    min_age: std::time::Duration,
) -> Result<u32, TransferError> {
    let directory = validate_directory(directory).await.map_err(|_| invalid())?;
    let mut entries = tokio::fs::read_dir(&directory).await?;
    let mut removed = 0;
    while let Some(entry) = entries.next_entry().await? {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if protected
            .iter()
            .any(|(root, staging)| root == &directory && staging == &name)
        {
            continue;
        }
        let meta = tokio::fs::symlink_metadata(entry.path()).await?;
        if !plain(&meta)
            || !meta.is_dir()
            || meta
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age < min_age)
        {
            continue;
        }
        // 没人引用的目录不知道原来多大：按上限放行。目录名已经说明它是这里的暂存。
        let candidate = Checkpoint {
            directory: directory.clone(),
            staging: name,
            name: "orphan".into(),
            size: MAX_BYTES,
            sha256: digest(b""),
            parts: vec![],
        };
        if candidate.valid() && candidate.cleanup().await.is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn empty_files_cancellation_and_bad_whole_digest_never_publish_unverified_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let empty = Checkpoint::create(&root, "empty", 0, &digest(b""))
            .await
            .unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            empty.publish_with_cancel(&cancel).await,
            Err(TransferError::Cancelled)
        ));
        assert!(!root.join("empty").exists());
        assert_eq!(empty.publish().await.unwrap().size, 0);
        empty.cleanup().await.unwrap();
        let mut bad = Checkpoint::create(&root, "bad", 3, &digest(b"xyz"))
            .await
            .unwrap();
        bad.append(b"abc").await.unwrap();
        assert!(matches!(
            bad.publish().await,
            Err(TransferError::HashMismatch)
        ));
        assert!(!root.join("bad").exists());
        bad.cleanup().await.unwrap();
        assert!(
            Checkpoint::create(&root, "too-big", MAX_BYTES + 1, &digest(b""))
                .await
                .is_err()
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_parts_and_changed_receive_directory_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let chosen = root.join("chosen");
        std::fs::create_dir(&chosen).unwrap();
        let mut cp = Checkpoint::create(&chosen, "received", 3, &digest(b"abc"))
            .await
            .unwrap();
        cp.append(b"abc").await.unwrap();
        let outside = root.join("outside");
        std::fs::write(&outside, b"abc").unwrap();
        let part = chosen.join(&cp.staging).join("0.chunk");
        std::fs::remove_file(&part).unwrap();
        std::os::unix::fs::symlink(&outside, &part).unwrap();
        assert!(cp.verify().await.is_err());
        assert!(cp.publish().await.is_err());
        assert!(cp.cleanup().await.is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"abc");
        std::fs::rename(&chosen, root.join("moved")).unwrap();
        std::fs::create_dir(&chosen).unwrap();
        assert!(cp.verify().await.is_err());
        assert!(cp.publish().await.is_err());
        assert!(!chosen.join("received").exists());
    }
    #[tokio::test]
    async fn resumes_verified_parts_and_publishes_idempotently_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let bytes = vec![42; CHUNK_BYTES as usize + 3];
        let mut checkpoint =
            Checkpoint::create(&root, "文件.bin", bytes.len() as u64, &digest(&bytes))
                .await
                .unwrap();
        checkpoint
            .append(&bytes[..CHUNK_BYTES as usize])
            .await
            .unwrap();
        let saved = serde_json::to_vec(&checkpoint).unwrap();
        let mut restored: Checkpoint = serde_json::from_slice(&saved).unwrap();
        restored.verify().await.unwrap();
        assert_eq!(restored.offset(), CHUNK_BYTES);
        restored
            .append(&bytes[CHUNK_BYTES as usize..])
            .await
            .unwrap();
        let received = restored.publish().await.unwrap();
        assert_eq!(tokio::fs::read(&received.path).await.unwrap(), bytes);
        restored.publish().await.unwrap();
        tokio::fs::write(&received.path, b"other").await.unwrap();
        assert!(matches!(
            restored.publish().await,
            Err(TransferError::FileExists)
        ));
        restored.cleanup().await.unwrap();
        assert_eq!(tokio::fs::read(&received.path).await.unwrap(), b"other");
    }
    #[tokio::test]
    async fn damaged_checkpoint_and_directory_replacement_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let mut cp = Checkpoint::create(&root, "a", 3, &digest(b"abc"))
            .await
            .unwrap();
        cp.append(b"abc").await.unwrap();
        tokio::fs::write(root.join(&cp.staging).join("0.chunk"), b"xyz")
            .await
            .unwrap();
        assert!(cp.verify().await.is_err());
        assert!(cp.publish().await.is_err());
        cp.staging = "../other".into();
        assert!(cp.cleanup().await.is_err());
        assert!(!root.join("a").exists());
    }
    /// 手写一份检查点：片数和大小由调用方给，片文件只占名字，不真写 1 MiB。
    /// `seq` 只用来让每次的暂存目录名不一样。
    fn staged(root: &Path, seq: u8, parts: usize, size: u64) -> (Checkpoint, PathBuf) {
        let checkpoint = Checkpoint {
            directory: root.to_path_buf(),
            staging: format!(".assemble-resume-{seq:032x}"),
            name: "big.bin".into(),
            size,
            sha256: digest(b""),
            parts: vec![digest(b"x"); parts],
        };
        assert!(checkpoint.valid());
        let staging = root.join(&checkpoint.staging);
        std::fs::create_dir(&staging).unwrap();
        for index in 0..parts {
            std::fs::write(staging.join(format!("{index}.chunk")), b"x").unwrap();
        }
        (checkpoint, staging)
    }
    #[tokio::test]
    async fn cleanup_rejects_a_late_invalid_entry_before_removing_any_parts() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (checkpoint, staging) = staged(&root, 1, 7, 7 * CHUNK_BYTES);
        std::fs::write(staging.join("7.chunk"), b"unconfirmed").unwrap();
        // 不假定目录排序，核对所有片的内容。APFS 实测最高片号出现在合法片之后，
        // 旧的一边核验一边删除循环在这个真实目录上会先删合法片，再遇到越界片。
        assert!(matches!(
            checkpoint.cleanup().await,
            Err(TransferError::HashMismatch)
        ));
        for index in 0..7 {
            assert_eq!(
                std::fs::read(staging.join(format!("{index}.chunk"))).unwrap(),
                b"x"
            );
        }
        assert_eq!(
            std::fs::read(staging.join("7.chunk")).unwrap(),
            b"unconfirmed"
        );
    }
    #[tokio::test]
    async fn cleanup_follows_the_size_and_sweeps_big_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        // 超过 101 片的检查点也要清得掉：2026-11-30 放开文件大小上限后，这里曾只认到第 100 片。
        let (big, staging) = staged(&root, 1, 150, 150 * CHUNK_BYTES);
        big.cleanup().await.unwrap();
        assert!(!staging.exists());
        // 最后一片之后还没记账的那一片也在清理之列：追加时先落盘、后记账。
        let (in_flight, staging) = staged(&root, 2, 2, 3 * CHUNK_BYTES);
        std::fs::write(staging.join("2.chunk"), b"half").unwrap();
        in_flight.cleanup().await.unwrap();
        assert!(!staging.exists());
        // 片号超出大小推出的上限：照旧拒绝，目录原样留着。
        let (small, staging) = staged(&root, 3, 2, 2 * CHUNK_BYTES);
        std::fs::write(staging.join("2.chunk"), b"x").unwrap();
        assert!(matches!(
            small.cleanup().await,
            Err(TransferError::HashMismatch)
        ));
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 3);
        // 刚建的目录不够一天：正式的清扫不碰它。
        assert_eq!(sweep(&root, &[]).await.unwrap(), 0);
        assert!(staging.exists());
        // 没人引用、放够久的孤儿：不知道原来的大小，也要能整目录删掉。
        let orphan_home = tempfile::tempdir().unwrap();
        let orphan_root = std::fs::canonicalize(orphan_home.path()).unwrap();
        let (_orphan, staging) = staged(&orphan_root, 4, 150, 150 * CHUNK_BYTES);
        assert_eq!(
            sweep_older_than(&orphan_root, &[], std::time::Duration::ZERO)
                .await
                .unwrap(),
            1
        );
        assert!(!staging.exists());
    }
}
