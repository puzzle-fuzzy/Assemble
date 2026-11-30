//! 上传使用流式暂存。压缩包和展开内容分两步申请真实磁盘空间。
use assemble_protocol::{primitives::Timestamp, sites::Version};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
};
use futures_util::StreamExt;
use serde::Deserialize;
use sqlx::Connection as _;
use std::{
    path::{Path as FsPath, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::{
    Runtime, archive, check_running, configured, id_valid,
    management::{self, VersionRow},
    new_id, storage_root, upload_stopped,
};
use crate::{
    admin::{AdminWrite, verify_writer_in},
    auth::WebSession,
    capacity,
    error::ApiError,
    http::Shared,
};

const STALL: Duration = Duration::from_secs(30);

#[derive(Deserialize, Default)]
pub(super) struct Options {
    #[serde(default)]
    spa: bool,
}

pub(super) async fn upload(
    State(state): State<Shared>,
    AdminWrite(actor): AdminWrite,
    Path(id): Path<String>,
    Query(options): Query<Options>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Version>, ApiError> {
    configured(&state)?;
    management::check_site(&state, &id).await?;
    let size = request_length(&headers)?;
    // 即使浏览器先断开，任务仍负责收束正文、归还预留并清理暂存。
    let version =
        tokio::spawn(async move { receive(state, actor, id, options.spa, size, body).await })
            .await
            .map_err(|_| ApiError::internal("static site upload worker failed"))??;
    Ok(Json(version))
}

fn request_length(headers: &HeaderMap) -> Result<u64, ApiError> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        != Some("application/zip")
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "SITE_INVALID_ARCHIVE",
            "send a ZIP file as application/zip",
        ));
    }
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&size| size > 0 && size <= assemble_protocol::primitives::MAX_FILE_SIZE)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::LENGTH_REQUIRED,
                "SITE_INVALID_ARCHIVE",
                "valid ZIP content length required",
            )
        })
}

/// 独立于请求/响应函数的生命周期。其他业务在写事务中读取这份尚未落盘的承诺。
struct Reservation<'a>(&'a Runtime);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        *self
            .0
            .reservation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

impl Reservation<'_> {
    async fn set(
        &self,
        state: &Shared,
        actor: &WebSession,
        temporary: &FsPath,
        id: &str,
        remaining: u64,
        peak: u64,
    ) -> Result<(), ApiError> {
        let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
        verify_writer_in(&mut tx, actor).await?;
        if !capacity::measure(&mut tx, state, id).await?.fits(remaining) {
            return Err(crate::uploads::capacity::full());
        }
        *self
            .0
            .reservation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((id.to_owned(), temporary.to_path_buf(), peak));
        // 在释放数据库写锁之前登记，避免另一条准入用掉同一份余量。
        tx.commit().await?;
        Ok(())
    }
}

async fn receive(
    state: Shared,
    actor: WebSession,
    project: String,
    spa: bool,
    size: u64,
    body: Body,
) -> Result<Version, ApiError> {
    let config = configured(&state)?;
    let _slot = state
        .sites
        .upload
        .try_lock()
        .map_err(|_| ApiError::conflict("SITE_BUSY", "another site upload is running"))?;
    check_running(&state.sites.stop)?;
    let reservation = Reservation(&state.sites);
    let root = storage_root(&state);
    let id = new_id()?;
    let key = new_id()?;
    let temporary = tempfile::Builder::new()
        .prefix("upload-")
        .tempdir_in(root.join("staging"))?;
    let compressed = temporary.path().join("upload.zip");
    let extracted = temporary.path().join("files");
    let compressed_peak = capacity::peak(&state, size, 1).await?;
    reservation
        .set(
            &state,
            &actor,
            temporary.path(),
            &id,
            compressed_peak,
            compressed_peak,
        )
        .await?;
    write_zip(body, &compressed, size, &state.sites.stop).await?;

    let unit = capacity::allocation_unit(&state).await?;
    let plan_path = compressed.clone();
    let stop = state.sites.stop.clone();
    let expanded =
        tokio::task::spawn_blocking(move || archive::required_space(&plan_path, unit, &stop)).await;
    check_running(&state.sites.stop)?;
    let expanded =
        expanded.map_err(|_| ApiError::internal("archive inspection worker failed"))??;
    let peak = compressed_peak
        .checked_add(expanded)
        .ok_or_else(crate::uploads::capacity::full)?;
    reservation
        .set(&state, &actor, temporary.path(), &id, expanded, peak)
        .await?;
    tokio::fs::create_dir(&extracted).await?;
    let extract_file = compressed.clone();
    let stop = state.sites.stop.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        let archive = archive::extract(&extract_file, &extracted, expanded, &stop)?;
        check_running(&stop)?;
        Ok::<_, ApiError>((archive, super::inspection::check(&extracted)?))
    })
    .await;
    check_running(&state.sites.stop)?;
    let (extracted_archive, inspection) =
        extracted.map_err(|_| ApiError::internal("archive extraction worker failed"))??;
    tokio::fs::remove_file(&compressed).await?;
    #[cfg(unix)]
    sync_directory(temporary.path()).await?;
    let row = VersionRow {
        id,
        preview_key: key,
        created_at: Timestamp::now().as_millis(),
        spa,
        size: i64::try_from(extracted_archive.size)
            .map_err(|_| ApiError::invalid("site size cannot be represented"))?,
        file_count: extracted_archive.file_count,
        first_published_at: None,
        inspection: serde_json::to_string(&inspection)
            .map_err(|_| ApiError::internal("site inspection cannot be serialized"))?,
    };
    let installed = root.join("versions").join(&row.id);
    let result = register(
        &state,
        config,
        &actor,
        &project,
        row,
        temporary.path(),
        &installed,
    )
    .await;
    if result.is_err() {
        // 提交出错时先读回登记状态。SQLite 回执未知时保留内容，重启再对账。
        cleanup_unregistered(&state, &installed).await;
    }
    result
}

async fn write_zip(
    body: Body,
    path: &FsPath,
    expected: u64,
    stop: &CancellationToken,
) -> Result<(), ApiError> {
    let mut output = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    let mut stream = body.into_data_stream();
    let mut written = 0_u64;
    loop {
        let next = tokio::select! {
            () = stop.cancelled() => return Err(upload_stopped()),
            next = tokio::time::timeout(STALL, stream.next()) => next.map_err(|_| {
                ApiError::new(
                    StatusCode::REQUEST_TIMEOUT,
                    "SITE_UPLOAD_INTERRUPTED",
                    "site upload stopped sending data",
                )
            })?,
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(|_| ApiError::invalid("incomplete ZIP request body"))?;
        written = written.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if written > expected {
            return Err(ApiError::invalid("ZIP content length does not match"));
        }
        output.write_all(&chunk).await?;
    }
    check_running(stop)?;
    if written != expected {
        return Err(ApiError::invalid("ZIP content length does not match"));
    }
    output.sync_all().await?;
    Ok(())
}

#[cfg(unix)]
async fn sync_directory(directory: &FsPath) -> Result<(), ApiError> {
    tokio::fs::File::open(directory).await?.sync_all().await?;
    Ok(())
}

async fn register(
    state: &Shared,
    config: &super::Config,
    actor: &WebSession,
    project: &str,
    row: VersionRow,
    temporary: &FsPath,
    installed: &FsPath,
) -> Result<Version, ApiError> {
    let mut connection = management::durable_connection(state).await?;
    let mut tx = connection.begin_with("BEGIN IMMEDIATE").await?;
    verify_writer_in(&mut tx, actor).await?;
    sqlx::query("INSERT INTO static_site_versions(id,site_id,preview_key,created_at,size,file_count,spa,inspection) VALUES (?,?,?,?,?,?,?,?)")
        .bind(&row.id).bind(project).bind(&row.preview_key).bind(row.created_at).bind(row.size)
        .bind(row.file_count).bind(row.spa).bind(&row.inspection).execute(&mut *tx).await?;
    management::audit(
        &mut tx,
        actor,
        "site.version_uploaded",
        &format!("{project}/{}", row.id),
    )
    .await?;
    check_running(&state.sites.stop)?;
    // 确认最终目录持久化后才提交登记。失败的临时文件不会被服务。
    tokio::fs::rename(temporary, installed).await?;
    #[cfg(unix)]
    {
        sync_directory(&storage_root(state).join("versions")).await?;
        sync_directory(&storage_root(state).join("staging")).await?;
    }
    let view = row.view(config)?;
    tx.commit().await?;
    Ok(view)
}

async fn cleanup_unregistered(state: &Shared, path: &FsPath) {
    let Some(id) = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|id| id_valid(id))
    else {
        return;
    };
    let found: Result<bool, sqlx::Error> =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM static_site_versions WHERE id=?)")
            .bind(id)
            .fetch_one(&state.pool)
            .await;
    if matches!(found, Ok(false)) {
        let _ = tokio::fs::remove_dir_all(path).await;
    }
}

pub(crate) async fn recover(state: &Shared) -> Result<(), ApiError> {
    let _slot = state.sites.upload.lock().await;
    let base = storage_root(state);
    let staging = base.join("staging");
    let versions = base.join("versions");
    tokio::fs::create_dir_all(&staging).await?;
    tokio::fs::create_dir_all(&versions).await?;
    #[cfg(unix)]
    {
        sync_directory(&base).await?;
        sync_directory(&state.config.data_dir).await?;
    }
    let mut entries = tokio::fs::read_dir(&staging).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_dir()
            && entry.file_name().to_string_lossy().starts_with("upload-")
        {
            tokio::fs::remove_dir_all(entry.path()).await?;
        }
    }
    sweep_versions(state, versions).await
}

pub(crate) async fn sweep(state: &Shared) -> Result<(), ApiError> {
    if state.config.sites.is_none() {
        return Ok(());
    }
    // 上传最终落盘与提交之间，清理不得把版本误判为孤立。
    let Ok(_slot) = state.sites.upload.try_lock() else {
        return Ok(());
    };
    sweep_versions(state, storage_root(state).join("versions")).await
}

async fn sweep_versions(state: &Shared, versions: PathBuf) -> Result<(), ApiError> {
    let mut entries = match tokio::fs::read_dir(versions).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_dir() {
            cleanup_unregistered(state, &entry.path()).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_interrupts_an_upload_waiting_for_more_data() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("upload.zip");
        let stop = CancellationToken::new();
        let stream = futures_util::stream::pending::<Result<axum::body::Bytes, std::io::Error>>();
        let upload = write_zip(Body::from_stream(stream), &path, 100, &stop);
        let cancel = async {
            while !path.exists() {
                tokio::task::yield_now().await;
            }
            stop.cancel();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(upload, cancel)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().status, StatusCode::SERVICE_UNAVAILABLE);
    }
}
