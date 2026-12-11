//! 私人文字闭环。后台只建立到期作业，模型调用始终在外部执行器。
mod captures;
mod reviews;
mod selected;
mod tasks;

use assemble_protocol::life::{Capture, Proposal, ProposalStatus, Review, ReviewStatus};
use assemble_protocol::primitives::{Timestamp, is_valid_id, to_hex};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

use crate::auth::Identity;
use crate::error::ApiError;
use crate::http::Shared;

type Tx<'a> = Transaction<'a, Sqlite>;
const BODY_LIMIT: usize = 512 * 1024;
const PAGE_BUDGET: usize = 1024 * 1024;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/v1/life/captures",
            get(captures::list).post(captures::create),
        )
        .route(
            "/v1/life/captures/{id}",
            get(captures::get)
                .put(captures::update)
                .delete(captures::remove),
        )
        .route("/v1/life/reviews", get(reviews::list))
        .route("/v1/life/reviews/claim", post(reviews::claim))
        .route("/v1/life/reviews/selected", post(selected::save))
        .route("/v1/life/reviews/{id}", get(reviews::get))
        .route("/v1/life/reviews/{id}/inputs", get(reviews::inputs))
        .route("/v1/life/reviews/{id}/heartbeat", post(reviews::heartbeat))
        .route("/v1/life/reviews/{id}/result", post(reviews::submit))
        .route("/v1/life/reviews/{id}/fail", post(reviews::fail))
        .route("/v1/life/reviews/{id}/retry", post(reviews::retry))
        .route("/v1/life/tasks", get(tasks::list).post(tasks::create))
        .route(
            "/v1/life/tasks/{id}",
            axum::routing::put(tasks::update).delete(tasks::remove),
        )
        .route("/v1/life/proposals/{id}/apply", post(tasks::apply))
        .route("/v1/life/proposals/{id}/dismiss", post(tasks::dismiss))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn(private_response))
}

async fn private_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    response
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    if body.len() > BODY_LIMIT {
        return Err(ApiError::invalid("life request is too large"));
    }
    serde_json::from_slice(body).map_err(|_| ApiError::invalid("invalid life request"))
}

fn encode(value: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_string(value).map_err(|_| ApiError::internal("life record encoding failed"))
}

fn decode<T: DeserializeOwned>(value: &str) -> Result<T, ApiError> {
    serde_json::from_str(value).map_err(|_| ApiError::internal("invalid life stored record"))
}

fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    Ok(to_hex(&Sha256::digest(encode(value)?.as_bytes())))
}

fn id() -> Result<String, ApiError> {
    crate::secrets::random_id().map_err(|_| ApiError::internal("life identifier unavailable"))
}

fn conflict(code: &'static str) -> ApiError {
    ApiError::conflict(code, "life state changed; read current state")
}

async fn revalidate(tx: &mut Tx<'_>, identity: &Identity) -> Result<(), ApiError> {
    let allowed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.account_id WHERE d.id=? AND d.account_id=? AND a.suspended_at IS NULL)")
        .bind(&identity.device_id).bind(&identity.account_id).fetch_one(&mut **tx).await?;
    if allowed {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

async fn audit(
    tx: &mut Tx<'_>,
    identity: &Identity,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO audit_log(account_id,device_id,source_kind,action,target,created_at) VALUES (?,?,'device',?,?,?)")
        .bind(&identity.account_id).bind(&identity.device_id).bind(action).bind(target)
        .bind(Timestamp::now().as_millis()).execute(&mut **tx).await?;
    Ok(())
}

async fn revision(tx: &mut Tx<'_>, account: &str) -> Result<i64, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT sequence FROM life_state WHERE account_id=?")
            .bind(account)
            .fetch_optional(&mut **tx)
            .await?
            .unwrap_or(0),
    )
}

async fn next_sequence(tx: &mut Tx<'_>, account: &str) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar("INSERT INTO life_state(account_id,sequence) VALUES(?,1) ON CONFLICT(account_id) DO UPDATE SET sequence=sequence+1 RETURNING sequence")
        .bind(account).fetch_one(&mut **tx).await?)
}

async fn replay(
    tx: &mut Tx<'_>,
    account: &str,
    operation: &str,
    key: &str,
    value: &impl Serialize,
) -> Result<Option<String>, ApiError> {
    if !assemble_protocol::life::valid_request_id(key) {
        return Err(ApiError::invalid("invalid life request identifier"));
    }
    let prior: Option<(String,String)> = sqlx::query_as("SELECT resource_id,fingerprint FROM life_requests WHERE account_id=? AND operation=? AND request_id=?")
        .bind(account).bind(operation).bind(key).fetch_optional(&mut **tx).await?;
    match prior {
        Some((resource, prior)) if prior == fingerprint(value)? => Ok(Some(resource)),
        Some(_) => Err(conflict("LIFE_REQUEST_CONFLICT")),
        None => Ok(None),
    }
}

async fn remember(
    tx: &mut Tx<'_>,
    account: &str,
    operation: &str,
    key: &str,
    value: &impl Serialize,
    resource: &str,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO life_requests(account_id,operation,request_id,fingerprint,resource_id) VALUES(?,?,?,?,?)")
        .bind(account).bind(operation).bind(key).bind(fingerprint(value)?).bind(resource).execute(&mut **tx).await?;
    Ok(())
}

async fn capture(
    tx: &mut Tx<'_>,
    account: &str,
    id: &str,
    tombstone: bool,
) -> Result<Capture, ApiError> {
    if !is_valid_id(id) {
        return Err(ApiError::not_found());
    }
    let data: String =
        sqlx::query_scalar("SELECT data FROM life_captures WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    let capture: Capture = decode(&data)?;
    if capture.deleted_at.is_some() && !tombstone {
        return Err(ApiError::not_found());
    }
    Ok(capture)
}

async fn review(tx: &mut Tx<'_>, account: &str, id: &str) -> Result<Review, ApiError> {
    let data: String =
        sqlx::query_scalar("SELECT data FROM life_reviews WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    decode(&data)
}

async fn save_review(tx: &mut Tx<'_>, account: &str, value: &Review) -> Result<(), ApiError> {
    sqlx::query("UPDATE life_reviews SET data=?,status=? WHERE account_id=? AND id=?")
        .bind(encode(value)?)
        .bind(crate::planner::spelling(&value.status))
        .bind(account)
        .bind(&value.id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn proposal(tx: &mut Tx<'_>, account: &str, id: &str) -> Result<Proposal, ApiError> {
    let data: String =
        sqlx::query_scalar("SELECT data FROM life_proposals WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    decode(&data)
}

async fn save_proposal(tx: &mut Tx<'_>, account: &str, value: &Proposal) -> Result<(), ApiError> {
    sqlx::query("UPDATE life_proposals SET data=? WHERE account_id=? AND id=?")
        .bind(encode(value)?)
        .bind(account)
        .bind(&value.id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 原文一变，旧执行代次立即失效；已采纳资源保持独立，不跟随撤销。
async fn invalidate(tx: &mut Tx<'_>, account: &str, capture_id: &str) -> Result<(), ApiError> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT r.id FROM life_reviews r JOIN life_review_inputs i ON i.review_id=r.id WHERE r.account_id=? AND i.capture_id=?")
        .bind(account).bind(capture_id).fetch_all(&mut **tx).await?;
    for id in ids {
        let mut value = review(tx, account, &id).await?;
        value.status = ReviewStatus::Invalidated;
        value.version += 1;
        value.updated_at = Timestamp::now();
        value.error_code = Some("LIFE_INPUT_CHANGED".into());
        save_review(tx, account, &value).await?;
        sqlx::query("UPDATE life_reviews SET fence=fence+1,worker_id=NULL,lease_until=NULL,result=NULL,result_fingerprint=NULL WHERE id=?")
            .bind(&id).execute(&mut **tx).await?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM life_proposals WHERE review_id=? AND account_id=?",
        )
        .bind(&id)
        .bind(account)
        .fetch_all(&mut **tx)
        .await?;
        for data in rows {
            let mut value: Proposal = decode(&data)?;
            if value.status == ProposalStatus::Pending {
                value.status = ProposalStatus::Invalidated;
                value.version += 1;
                save_proposal(tx, account, &value).await?;
            }
        }
    }
    Ok(())
}

pub use reviews::enqueue_due;

pub fn start(state: Shared, stop: tokio_util::sync::CancellationToken) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! { ()=stop.cancelled()=>return, _=ticker.tick()=>{} }
            if let Ok(accounts) = reviews::enqueue_due_accounts(&state.pool, Timestamp::now()).await
            {
                for account in accounts {
                    state.hub.content_changed(
                        &account,
                        assemble_protocol::content::ContentResource::Life,
                    );
                }
            } else {
                tracing::warn!("life review queue refresh failed");
            }
        }
    });
}
