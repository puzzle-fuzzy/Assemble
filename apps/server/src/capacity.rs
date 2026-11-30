//! 只按真实磁盘准入；在写事务中扣除其他任务尚未落盘的空间承诺。
use crate::{error::ApiError, http::Shared};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Space {
    pub available: u64,
    pub committed: u64,
}
impl Space {
    pub fn usable(self) -> u64 {
        self.available.saturating_sub(self.committed)
    }
    pub fn fits(self, wanted: u64) -> bool {
        wanted <= self.usable()
    }
}

pub(crate) async fn allocation_unit(state: &Shared) -> Result<u64, ApiError> {
    let root = state.config.data_dir.clone();
    tokio::task::spawn_blocking(move || fs4::allocation_granularity(root))
        .await
        .map_err(|_| ApiError::internal("disk allocation worker failed"))?
        .map_err(|_| ApiError::internal("disk allocation size is unavailable"))
        .and_then(|unit| {
            if unit > 0 {
                Ok(unit)
            } else {
                Err(ApiError::internal("invalid disk allocation size"))
            }
        })
}

pub(crate) async fn peak(state: &Shared, size: u64, copies: u64) -> Result<u64, ApiError> {
    let unit = allocation_unit(state).await?;
    size.div_ceil(unit)
        .checked_mul(unit)
        .and_then(|one| one.checked_mul(copies))
        .ok_or_else(|| ApiError::invalid("storage size cannot be represented"))
}

pub(crate) async fn measure(
    tx: &mut Transaction<'_, Sqlite>,
    state: &Shared,
    exclude: &str,
) -> Result<Space, ApiError> {
    let uploads: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT r.id,r.bytes,u.size FROM upload_reservations r LEFT JOIN drive_uploads u ON u.id=r.id WHERE r.id<>? AND r.bytes>0",
    )
    .bind(exclude)
    .fetch_all(&mut **tx)
    .await?;
    let magnets: Vec<(String, String, i64, Vec<u8>, String)> = sqlx::query_as(
        "SELECT account_id,id,reserved_bytes,metadata,file_ids FROM hosted_magnets WHERE id<>? AND reserved_bytes>0",
    )
    .bind(exclude)
    .fetch_all(&mut **tx)
    .await?;
    let root = state.config.data_dir.clone();
    let mut claims = Vec::new();
    for (id, bytes, size) in uploads {
        if !assemble_protocol::primitives::is_valid_id(&id) {
            return Err(ApiError::internal("invalid capacity reservation"));
        }
        let planned = match size {
            Some(size) => peak(state, positive(size)?, 3).await?.max(positive(bytes)?),
            None => positive(bytes)?,
        };
        claims.push((root.join("uploads").join(id), planned));
    }
    for (owner, id, bytes, metadata, ids) in magnets {
        if !super::magnets::valid_id(&id) {
            return Err(ApiError::internal("invalid capacity reservation"));
        }
        let ids: Vec<u32> = serde_json::from_str(&ids)
            .map_err(|_| ApiError::internal("invalid capacity selection"))?;
        let planned = assemble_download::hosted::Account::physical_reservation(
            &metadata,
            &ids,
            allocation_unit(state).await?,
        )
        .map_err(|_| ApiError::internal("invalid capacity metadata"))?
        .max(positive(bytes)?);
        let account = assemble_protocol::primitives::to_hex(&Sha256::digest(owner.as_bytes()));
        claims.push((
            root.join("hosted-magnets/accounts")
                .join(account)
                .join("jobs")
                .join(id),
            planned,
        ));
    }
    if let Some(pending) = state.sites.pending(exclude) {
        claims.push(pending);
    }
    let space = tokio::task::spawn_blocking(move || measured(&root, &claims))
        .await
        .map_err(|_| ApiError::internal("disk capacity worker failed"))?
        .map_err(|_| ApiError::internal("disk capacity is unavailable"))?;
    #[cfg(test)]
    let space = match state.config.disk_available_for_test {
        Some(available) => Space { available, ..space },
        None => space,
    };
    Ok(space)
}

fn positive(value: i64) -> Result<u64, ApiError> {
    u64::try_from(value).map_err(|_| ApiError::internal("invalid capacity reservation"))
}

fn measured(root: &Path, claims: &[(PathBuf, u64)]) -> std::io::Result<Space> {
    if !root.is_dir() {
        return Err(std::io::Error::other("storage directory is unavailable"));
    }
    let mut committed = 0_u64;
    for (path, peak) in claims {
        committed = committed.saturating_add(peak.saturating_sub(allocated(path)?));
    }
    // 先量已写入内容、后查空闲量，期间继续写入至多使结果更保守。
    Ok(Space {
        available: fs4::available_space(root)?,
        committed,
    })
}

fn allocated(root: &Path) -> std::io::Result<u64> {
    // 未落盘的预留仍全额计入；路径不可检查或被换成链接时，各平台都应明确拒绝。
    let metadata = match std::fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::other("unexpected capacity path link"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mut pending = vec![root.to_path_buf()];
        let mut inodes = std::collections::HashSet::new();
        let mut size = 0_u64;
        let mut visited = 0_u32;
        while let Some(path) = pending.pop() {
            visited += 1;
            if visited > 500_000 {
                return Err(std::io::Error::other(
                    "capacity scan exceeded its work bound",
                ));
            }
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if meta.file_type().is_symlink() {
                return Err(std::io::Error::other("unexpected capacity path link"));
            }
            if meta.is_dir() {
                // 暂存目录可能在扫描期间发布或清理，保留余量供尚未结算的预留使用。
                let entries = match std::fs::read_dir(path) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                for entry in entries {
                    match entry {
                        Ok(entry) => pending.push(entry.path()),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
            } else if meta.is_file() && inodes.insert((meta.dev(), meta.ino())) {
                // BT 文件可以稀疏预分配；长度和硬链接数都不代表实际占用。
                size = size.saturating_add(meta.blocks().saturating_mul(512));
            }
        }
        Ok(size)
    }
    #[cfg(not(unix))]
    {
        // 没有可去重的物理块计量时，不提前返还预留，不能按稀疏文件长度猜空间。
        Ok(0)
    }
}

pub(crate) async fn available(state: &Shared) -> Result<u64, ApiError> {
    let mut tx = state.pool.begin().await?;
    Ok(measure(&mut tx, state, "").await?.usable())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admissions_use_real_free_space_less_outstanding_work() {
        let space = Space {
            available: 1000,
            committed: 600,
        };
        assert!(space.fits(400));
        assert!(!space.fits(401));
        assert_eq!(
            Space {
                available: 100,
                committed: 200
            }
            .usable(),
            0
        );
    }

    #[test]
    fn missing_and_unwritten_paths_keep_their_reservations_and_invalid_paths_fail() {
        let directory = tempfile::tempdir().unwrap();
        let empty = directory.path().join("empty");
        std::fs::File::create(&empty).unwrap();
        let missing = directory.path().join("not-written-yet");
        let space = measured(directory.path(), &[(empty, 1024), (missing, 2048)]).unwrap();
        assert_eq!(space.committed, 3072);
        assert!(allocated(Path::new("\0")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn sparse_lengths_and_duplicate_hard_links_are_not_charged_twice() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sparse");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        assert_eq!(allocated(directory.path()).unwrap(), 0);
        std::fs::write(&path, vec![7_u8; 8192]).unwrap();
        let one = allocated(directory.path()).unwrap();
        assert!(one >= 8192);
        std::fs::hard_link(&path, directory.path().join("sealed")).unwrap();
        assert_eq!(allocated(directory.path()).unwrap(), one);
    }
}
