//! 账户设备共用一份文本；不经管理端或助手工具暴露，条件写入在同一写锁内完成。
use assemble_protocol::{
    primitives::Timestamp,
    shared_text::{MAX_TEXT_BYTES, SharedText},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::get,
};

use crate::{
    auth::Identity,
    error::ApiError,
    http::{Shared, read_json},
};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/v1/shared-text", get(read).put(write))
        // JSON 对控制字符可能用六字节转义，限制按解码后的 UTF-8 正文计算。
        .layer(DefaultBodyLimit::max(MAX_TEXT_BYTES * 6 + 128))
        .layer(middleware::from_fn(private_response))
}

async fn private_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn load(
    executor: impl sqlx::SqliteExecutor<'_>,
    account: &str,
) -> Result<SharedText, ApiError> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT text,version FROM shared_text WHERE account_id=?")
            .bind(account)
            .fetch_optional(executor)
            .await?;
    Ok(
        row.map_or_else(SharedText::default, |(text, version)| SharedText {
            text,
            version,
        }),
    )
}

async fn read(
    State(state): State<Shared>,
    identity: Identity,
) -> Result<Json<SharedText>, ApiError> {
    Ok(Json(load(&state.pool, &identity.account_id).await?))
}

async fn write(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<Json<SharedText>, ApiError> {
    let input: SharedText = read_json(&body)?;
    if !input.valid() {
        return Err(ApiError::invalid("invalid shared text or expected version"));
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    // 请求提取身份之后可能等过写锁；撤销设备或停用账户不能在这里继续写入。
    crate::planner::revalidate_write(&mut *tx, &identity).await?;
    let current = load(&mut *tx, &identity.account_id).await?;
    if input.version != current.version {
        return Err(crate::planner::version_conflict());
    }
    if input.text == current.text {
        tx.commit().await?;
        return Ok(Json(current));
    }
    let saved = SharedText {
        text: input.text,
        version: current
            .version
            .checked_add(1)
            .ok_or_else(|| ApiError::internal("shared text version exhausted"))?,
    };
    sqlx::query("INSERT INTO shared_text(account_id,text,version) VALUES(?,?,?) ON CONFLICT(account_id) DO UPDATE SET text=excluded.text,version=excluded.version")
        .bind(&identity.account_id).bind(&saved.text).bind(saved.version).execute(&mut *tx).await?;
    // 审计只保留真实操作者与固定动作，不能把共享原文或其摘要放进诊断与事件。
    sqlx::query("INSERT INTO audit_log(account_id,device_id,source_kind,action,created_at) VALUES(?,?,'device','shared_text.updated',?)")
        .bind(&identity.account_id).bind(&identity.device_id).bind(Timestamp::now().as_millis()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assemble_store::secret::SecretString;

    #[tokio::test]
    async fn a_device_or_account_revoked_while_waiting_for_the_write_lock_cannot_save() {
        for suspend in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut server = crate::http::TestServer::start_default(directory.path())
                .await
                .unwrap();
            let account = crate::accounts::create(
                &server.state.pool,
                "shared-fixture",
                "Fixture",
                SecretString::new("synthetic fixture password"),
            )
            .await
            .unwrap();
            sqlx::query("INSERT INTO devices(id,account_id,name,platform,token_hash,created_at) VALUES('shared-device',?,'Fixture','macos',?,1)")
                .bind(&account.id).bind("0".repeat(64)).execute(&server.state.pool).await.unwrap();
            let identity = Identity {
                account_id: account.id.clone(),
                device_id: "shared-device".into(),
                device_name: "Fixture".into(),
            };
            let mut locked = server
                .state
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .unwrap();
            let body = Bytes::from_static(br#"{"text":"synthetic text","version":0}"#);
            let mut waiting = Box::pin(write(State(server.state.clone()), identity, body));
            assert!(futures_util::poll!(&mut waiting).is_pending());
            if suspend {
                sqlx::query("UPDATE accounts SET suspended_at=1 WHERE id=?")
                    .bind(&account.id)
                    .execute(&mut *locked)
                    .await
                    .unwrap();
            } else {
                sqlx::query("DELETE FROM devices WHERE id='shared-device'")
                    .execute(&mut *locked)
                    .await
                    .unwrap();
            }
            locked.commit().await.unwrap();
            assert_eq!(
                waiting.await.unwrap_err().status,
                axum::http::StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM shared_text")
                    .fetch_one(&server.state.pool)
                    .await
                    .unwrap(),
                0
            );
            server.stop().await;
            server.state.pool.close().await;
        }
    }
}
