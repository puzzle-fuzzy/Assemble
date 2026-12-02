//! 新旧上传共用的事务准入；预留只计一次，已确认分片不重复扣除物理空间。
use crate::{auth::Identity, error::ApiError, http::Shared};
use assemble_protocol::error::codes;
use axum::http::StatusCode;
use sqlx::{Sqlite, Transaction};

pub(crate) fn full() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        codes::STORAGE_FULL,
        "server disk space is insufficient",
    )
}

pub(crate) async fn check(
    tx: &mut Transaction<'_, Sqlite>,
    state: &Shared,
    account: &str,
    size: u64,
    logical: u64,
    exclude: &str,
) -> Result<(), ApiError> {
    let _ = (account, logical);
    if !crate::capacity::measure(tx, state, exclude)
        .await?
        .fits(size)
    {
        return Err(full());
    }
    Ok(())
}

pub(crate) async fn reserve(
    tx: &mut Transaction<'_, Sqlite>,
    state: &Shared,
    identity: &Identity,
    id: &str,
    size: u64,
    logical: u64,
    expires: i64,
) -> Result<(), ApiError> {
    check(tx, state, &identity.account_id, size, logical, id).await?;
    sqlx::query("INSERT INTO upload_reservations(id,account_id,logical_bytes,bytes,expires_at) VALUES (?,?,?,?,?)")
        .bind(id).bind(&identity.account_id).bind(i64::try_from(logical).map_err(|_| full())?)
        .bind(i64::try_from(size).map_err(|_| full())?).bind(expires).execute(&mut **tx).await?;
    Ok(())
}

pub(crate) async fn release(tx: &mut Transaction<'_, Sqlite>, id: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM upload_reservations WHERE id=?")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 老接口仍完整接收并验摘要，不形成面向调用者的内容存在性接口。
pub(crate) async fn legacy_reserve(
    state: &Shared,
    identity: &Identity,
    size: u64,
    digest: &str,
    drive: bool,
) -> Result<String, ApiError> {
    let id =
        crate::secrets::random_id().map_err(|_| ApiError::internal("random generation failed"))?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    crate::drive_tree::revalidate(&mut tx, identity).await?;
    let _ = digest;
    reserve(
        &mut tx,
        state,
        identity,
        &id,
        crate::capacity::peak(state, size, 1).await?,
        if drive { size } else { 0 },
        assemble_protocol::primitives::Timestamp::now().as_millis() + 7_200_000,
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub(crate) async fn legacy_finish(state: &Shared, id: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM upload_reservations WHERE id=?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    Ok(())
}

pub(crate) async fn commit_check(
    tx: &mut Transaction<'_, Sqlite>,
    _state: &Shared,
    identity: &Identity,
    id: &str,
    size: u64,
    digest: &str,
    drive: bool,
) -> Result<(), ApiError> {
    crate::drive_tree::revalidate(tx, identity).await?;
    let _ = (id, size, digest, drive);
    Ok(())
}
