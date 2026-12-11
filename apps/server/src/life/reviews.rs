use super::{
    ApiError, Identity, PAGE_BUDGET, Proposal, ProposalStatus, Review, ReviewStatus, Shared,
    Timestamp, Tx, audit, conflict, decode, encode, fingerprint, id, read, remember, replay,
    revalidate, review, revision, save_review,
};
use assemble_protocol::life::{
    self, ClaimedReview, LeaseInput, ReviewClaim, ReviewClaimInput, ReviewDetail, ReviewFail,
    ReviewFailureCode, ReviewInput, ReviewInputQuery, ReviewInputs, ReviewLease, ReviewList,
    ReviewSubmit,
};
use assemble_protocol::schedule::Versioned;
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
};
use chrono::{DateTime, NaiveDate, Utc};

async fn insert(
    tx: &mut Tx<'_>,
    account: &str,
    date: String,
    due: Timestamp,
    key: &str,
    manual: bool,
    now: Timestamp,
) -> Result<String, ApiError> {
    if let Some(prior) = sqlx::query_scalar::<_, String>(
        "SELECT id FROM life_reviews WHERE account_id=? AND slot_key=?",
    )
    .bind(account)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(prior);
    }
    let value = Review {
        id: id()?,
        version: 1,
        slot_date: date,
        manual,
        due_at: due,
        status: ReviewStatus::Queued,
        attempt: 0,
        input_through: 0,
        created_at: now,
        updated_at: now,
        error_code: None,
    };
    sqlx::query("INSERT INTO life_reviews(id,account_id,slot_date,slot_key,status,data) VALUES(?,?,?,?,?,?)")
        .bind(&value.id).bind(account).bind(&value.slot_date).bind(key).bind("queued").bind(encode(&value)?).execute(&mut **tx).await?;
    Ok(value.id)
}

/// 建立最近一个到期日槽；队列可恢复，执行模型不在服务端。
pub async fn enqueue_due(pool: &sqlx::SqlitePool, now: Timestamp) -> Result<(), ApiError> {
    enqueue_due_accounts(pool, now).await.map(|_| ())
}

pub(super) async fn enqueue_due_accounts(
    pool: &sqlx::SqlitePool,
    now: Timestamp,
) -> Result<Vec<String>, ApiError> {
    let (date, due) = life::daily_slot(now);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let accounts:Vec<String>=sqlx::query_scalar("SELECT s.account_id FROM life_state s JOIN accounts a ON a.id=s.account_id WHERE s.sequence>s.processed_through AND a.suspended_at IS NULL AND EXISTS(SELECT 1 FROM life_captures c WHERE c.account_id=s.account_id AND c.sequence>s.processed_through AND julianday(json_extract(c.data,'$.updatedAt'))<=julianday(?))")
        .bind(encode(&due)?.trim_matches('"')).fetch_all(&mut *tx).await?;
    let mut changed = Vec::new();
    for account in accounts {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM life_reviews WHERE account_id=? AND slot_key=?)",
        )
        .bind(&account)
        .bind(format!("scheduled:{date}"))
        .fetch_one(&mut *tx)
        .await?;
        insert(
            &mut tx,
            &account,
            date.clone(),
            due,
            &format!("scheduled:{date}"),
            false,
            now,
        )
        .await?;
        if !exists {
            changed.push(account);
        }
    }
    tx.commit().await?;
    Ok(changed)
}

pub(super) async fn detail(
    tx: &mut Tx<'_>,
    account: &str,
    id: &str,
) -> Result<ReviewDetail, ApiError> {
    let review = review(tx, account, id).await?;
    let data: Option<String> =
        sqlx::query_scalar("SELECT result FROM life_reviews WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let proposals: Vec<String> = sqlx::query_scalar(
        "SELECT data FROM life_proposals WHERE account_id=? AND review_id=? ORDER BY rowid",
    )
    .bind(account)
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(ReviewDetail {
        review,
        result: data.map(|value| decode(&value)).transpose()?,
        proposals: proposals
            .iter()
            .map(|value| decode(value))
            .collect::<Result<_, _>>()?,
    })
}

pub(super) async fn list(
    State(state): State<Shared>,
    identity: Identity,
) -> Result<Json<ReviewList>, ApiError> {
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT data FROM life_reviews WHERE account_id=? ORDER BY rowid DESC LIMIT 100",
    )
    .bind(&identity.account_id)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(ReviewList {
        items: rows
            .iter()
            .map(|value| decode(value))
            .collect::<Result<_, _>>()?,
    }))
}

pub(super) async fn get(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
) -> Result<Json<ReviewDetail>, ApiError> {
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    Ok(Json(detail(&mut tx, &identity.account_id, &id).await?))
}

async fn lease(
    tx: &mut Tx<'_>,
    identity: &Identity,
    id: &str,
    fence: i64,
    now: Timestamp,
) -> Result<ReviewLease, ApiError> {
    if is_selected(tx, &identity.account_id, id).await? {
        return Err(conflict("LIFE_LEASE_STALE"));
    }
    let row:Option<(String,i64,String,Option<i64>)>=sqlx::query_as("SELECT status,fence,coalesce(worker_id,''),lease_until FROM life_reviews WHERE account_id=? AND id=?")
        .bind(&identity.account_id).bind(id).fetch_optional(&mut **tx).await?;
    let Some((status, current, worker, until)) = row else {
        return Err(ApiError::not_found());
    };
    if status != "running"
        || current != fence
        || worker != identity.device_id
        || until.is_none_or(|until| until <= now.as_millis())
    {
        return Err(conflict("LIFE_LEASE_STALE"));
    }
    Ok(ReviewLease {
        fence,
        expires_at: Timestamp::from_millis(until.unwrap_or(0))
            .ok_or_else(|| ApiError::internal("invalid life lease time"))?,
    })
}

async fn valid_inputs(tx: &mut Tx<'_>, account: &str, id: &str) -> Result<(), ApiError> {
    let changed:i64=sqlx::query_scalar("SELECT count(*) FROM life_review_inputs i LEFT JOIN life_captures c ON c.id=i.capture_id AND c.account_id=? WHERE i.review_id=? AND (c.id IS NULL OR c.version!=i.version OR c.deleted_at IS NOT NULL)")
        .bind(account).bind(id).fetch_one(&mut **tx).await?;
    if changed > 0 {
        Err(conflict("LIFE_INPUT_CHANGED"))
    } else {
        Ok(())
    }
}

async fn manual_review(
    tx: &mut Tx<'_>,
    identity: &Identity,
    input: &ReviewClaimInput,
    now: Timestamp,
) -> Result<Option<String>, ApiError> {
    if !input.manual {
        return Ok(None);
    }
    let today = DateTime::<Utc>::from_timestamp_millis(now.as_millis() + 8 * 3_600_000)
        .ok_or_else(|| ApiError::invalid("invalid review date"))?
        .date_naive();
    let date = input.slot_date.as_ref().map_or(Ok(today), |date| {
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .map_err(|_| ApiError::invalid("invalid review date"))
    })?;
    if date > today
        || input
            .slot_date
            .as_ref()
            .is_some_and(|date| !life::valid_date(date))
    {
        return Err(ApiError::invalid("future review date is not allowed"));
    }
    let due = Timestamp::from_millis(
        date.and_hms_opt(10, 0, 0)
            .ok_or_else(|| ApiError::invalid("invalid review date"))?
            .and_utc()
            .timestamp_millis(),
    )
    .ok_or_else(|| ApiError::invalid("invalid review date"))?;
    let prior = replay(
        tx,
        &identity.account_id,
        "review.manual",
        &input.request_id,
        input,
    )
    .await?;
    let id = insert(
        tx,
        &identity.account_id,
        date.to_string(),
        due,
        &format!("manual:{}", input.request_id),
        true,
        now,
    )
    .await?;
    if prior.is_none() {
        remember(
            tx,
            &identity.account_id,
            "review.manual",
            &input.request_id,
            input,
            &id,
        )
        .await?;
    }
    Ok(Some(id))
}

async fn freeze(
    tx: &mut Tx<'_>,
    identity: &Identity,
    input: &ReviewClaimInput,
    id: &str,
    mut value: Review,
    now: Timestamp,
) -> Result<ClaimedReview, ApiError> {
    if is_selected(tx, &identity.account_id, id).await? {
        return Err(conflict("LIFE_REVIEW_NOT_CLAIMABLE"));
    }
    value.status = ReviewStatus::Running;
    value.attempt += 1;
    value.version += 1;
    value.updated_at = now;
    value.error_code = None;
    value.input_through = revision(tx, &identity.account_id).await?;
    sqlx::query("DELETE FROM life_review_inputs WHERE review_id=?")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let processed: i64 =
        sqlx::query_scalar("SELECT processed_through FROM life_state WHERE account_id=?")
            .bind(&identity.account_id)
            .fetch_optional(&mut **tx)
            .await?
            .unwrap_or(0);
    if !value.manual {
        // 晚到的新版本留到后续日槽；保留连续序号前缀，时钟回拨也不跳过中间资料。
        let late:Option<i64>=sqlx::query_scalar("SELECT min(sequence) FROM life_captures WHERE account_id=? AND sequence>? AND julianday(json_extract(data,'$.updatedAt'))>julianday(?)")
            .bind(&identity.account_id).bind(processed).bind(encode(&value.due_at)?.trim_matches('"')).fetch_one(&mut **tx).await?;
        value.input_through = late
            .map_or(value.input_through, |sequence| sequence - 1)
            .max(processed);
    }
    let captures:Vec<(String,i64)>=sqlx::query_as("SELECT id,version FROM life_captures WHERE account_id=? AND sequence>? AND sequence<=? AND deleted_at IS NULL ORDER BY sequence")
        .bind(&identity.account_id).bind(processed).bind(value.input_through).fetch_all(&mut **tx).await?;
    for (index, (capture, version)) in captures.into_iter().enumerate() {
        sqlx::query(
            "INSERT INTO life_review_inputs(review_id,capture_id,version,position) VALUES(?,?,?,?)",
        )
        .bind(id)
        .bind(capture)
        .bind(version)
        .bind(i64::try_from(index).map_err(|_| ApiError::internal("too many life inputs"))? + 1)
        .execute(&mut **tx)
        .await?;
    }
    save_review(tx, &identity.account_id, &value).await?;
    let expires_at = Timestamp::from_millis(now.as_millis() + life::LEASE_MILLIS)
        .ok_or_else(|| ApiError::internal("invalid life lease"))?;
    let fence:i64=sqlx::query_scalar("UPDATE life_reviews SET fence=fence+1,worker_id=?,lease_until=? WHERE id=? RETURNING fence")
        .bind(&identity.device_id).bind(expires_at.as_millis()).bind(id).fetch_one(&mut **tx).await?;
    sqlx::query("INSERT INTO life_review_claims(account_id,device_id,request_id,review_id,fence,fingerprint) VALUES(?,?,?,?,?,?)")
        .bind(&identity.account_id).bind(&identity.device_id).bind(&input.request_id).bind(id).bind(fence).bind(fingerprint(&input)?).execute(&mut **tx).await?;
    audit(tx, identity, "life.review.claimed", id).await?;
    Ok(ClaimedReview {
        review: value,
        lease: ReviewLease { fence, expires_at },
    })
}

async fn bind_claim_intent(
    tx: &mut Tx<'_>,
    identity: &Identity,
    input: &ReviewClaimInput,
) -> Result<(), ApiError> {
    let intent = format!("review.claim.intent:{}", identity.device_id);
    if replay(tx, &identity.account_id, &intent, &input.request_id, input)
        .await?
        .is_none()
    {
        remember(
            tx,
            &identity.account_id,
            &intent,
            &input.request_id,
            input,
            &input.request_id,
        )
        .await?;
    }
    Ok(())
}

async fn completed_owner(
    tx: &mut Tx<'_>,
    identity: &Identity,
    id: &str,
    fence: i64,
) -> Result<(), ApiError> {
    let owner: (i64, Option<String>) =
        sqlx::query_as("SELECT fence,worker_id FROM life_reviews WHERE account_id=? AND id=?")
            .bind(&identity.account_id)
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    if owner.0 != fence || owner.1.as_deref() != Some(identity.device_id.as_str()) {
        return Err(conflict("LIFE_LEASE_STALE"));
    }
    Ok(())
}

pub(super) async fn claim(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<Json<ReviewClaim>, ApiError> {
    let input: ReviewClaimInput = read(&body)?;
    if !life::valid_request_id(&input.request_id) || (!input.manual && input.slot_date.is_some()) {
        return Err(ApiError::invalid("invalid review claim"));
    }
    let now = Timestamp::now();
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    bind_claim_intent(&mut tx, &identity, &input).await?;
    let (date, due) = life::daily_slot(now);
    let pending:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM life_state s WHERE s.account_id=? AND s.sequence>s.processed_through AND EXISTS(SELECT 1 FROM life_captures c WHERE c.account_id=s.account_id AND c.sequence>s.processed_through AND julianday(json_extract(c.data,'$.updatedAt'))<=julianday(?)))")
        .bind(&identity.account_id).bind(encode(&due)?.trim_matches('"')).fetch_one(&mut *tx).await?;
    if pending {
        insert(
            &mut tx,
            &identity.account_id,
            date.clone(),
            due,
            &format!("scheduled:{date}"),
            false,
            now,
        )
        .await?;
    }
    if let Some((prior,fence,prior_fingerprint))=sqlx::query_as::<_,(String,i64,String)>("SELECT review_id,fence,fingerprint FROM life_review_claims WHERE account_id=? AND device_id=? AND request_id=?")
        .bind(&identity.account_id).bind(&identity.device_id).bind(&input.request_id).fetch_optional(&mut *tx).await?{
        if prior_fingerprint!=fingerprint(&input)?{return Err(conflict("LIFE_REQUEST_CONFLICT"));}
        let value=review(&mut tx,&identity.account_id,&prior).await?;
        let claim=if value.status==ReviewStatus::Completed{None}else{Some(ClaimedReview{review:value,lease:lease(&mut tx,&identity,&prior,fence,now).await?})};
        return Ok(Json(ReviewClaim{claim}));
    }
    let manual_id = manual_review(&mut tx, &identity, &input, now).await?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT data FROM life_reviews WHERE account_id=? AND status='running' AND lease_until<=? AND slot_key NOT GLOB 'selected:*'",
    )
    .bind(&identity.account_id)
    .bind(now.as_millis())
    .fetch_all(&mut *tx)
    .await?;
    for data in rows {
        let mut value: Review = decode(&data)?;
        value.status = if value.attempt < life::MAX_ATTEMPTS {
            ReviewStatus::Queued
        } else {
            ReviewStatus::Failed
        };
        value.version += 1;
        value.updated_at = now;
        value.error_code = Some("LIFE_LEASE_EXPIRED".into());
        save_review(&mut tx, &identity.account_id, &value).await?;
        sqlx::query(
            "UPDATE life_reviews SET fence=fence+1,worker_id=NULL,lease_until=NULL WHERE id=?",
        )
        .bind(&value.id)
        .execute(&mut *tx)
        .await?;
    }
    let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM life_reviews WHERE account_id=? AND status='running' AND lease_until>?)")
        .bind(&identity.account_id).bind(now.as_millis()).fetch_one(&mut *tx).await?;
    if active {
        tx.commit().await?;
        return Ok(Json(ReviewClaim { claim: None }));
    }
    let selected = if let Some(id) = manual_id {
        Some(id)
    } else {
        sqlx::query_scalar("SELECT id FROM life_reviews WHERE account_id=? AND status='queued' AND retry_after<=? AND slot_key NOT GLOB 'selected:*' ORDER BY CASE WHEN json_extract(data,'$.attempt')>0 THEN 0 ELSE 1 END,slot_date,rowid LIMIT 1")
            .bind(&identity.account_id).bind(now.as_millis()).fetch_optional(&mut *tx).await?
    };
    let Some(id) = selected else {
        tx.commit().await?;
        return Ok(Json(ReviewClaim { claim: None }));
    };
    let value = review(&mut tx, &identity.account_id, &id).await?;
    if value.status == ReviewStatus::Completed {
        tx.commit().await?;
        return Ok(Json(ReviewClaim { claim: None }));
    }
    if value.status != ReviewStatus::Queued || value.attempt >= life::MAX_ATTEMPTS {
        return Err(conflict("LIFE_REVIEW_NOT_CLAIMABLE"));
    }
    let retry_after: i64 = sqlx::query_scalar("SELECT retry_after FROM life_reviews WHERE id=?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    if retry_after > now.as_millis() {
        return Err(conflict("LIFE_REVIEW_BACKOFF"));
    }
    let claimed = freeze(&mut tx, &identity, &input, &id, value, now).await?;
    tx.commit().await?;
    Ok(Json(ReviewClaim {
        claim: Some(claimed),
    }))
}

pub(super) async fn heartbeat(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<ReviewLease>, ApiError> {
    let input: LeaseInput = read(&body)?;
    let now = Timestamp::now();
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    lease(&mut tx, &identity, &id, input.fence, now).await?;
    valid_inputs(&mut tx, &identity.account_id, &id).await?;
    let expires_at = Timestamp::from_millis(now.as_millis() + life::LEASE_MILLIS)
        .ok_or_else(|| ApiError::internal("invalid life lease"))?;
    sqlx::query("UPDATE life_reviews SET lease_until=? WHERE id=?")
        .bind(expires_at.as_millis())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(ReviewLease {
        fence: input.fence,
        expires_at,
    }))
}

pub(super) async fn inputs(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    Query(input): Query<ReviewInputQuery>,
) -> Result<Json<ReviewInputs>, ApiError> {
    if input.after < 0 || !(1..=100).contains(&input.page_size) {
        return Err(ApiError::invalid("invalid review input page"));
    }
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    lease(&mut tx, &identity, &id, input.fence, Timestamp::now()).await?;
    valid_inputs(&mut tx, &identity.account_id, &id).await?;
    let review = review(&mut tx, &identity.account_id, &id).await?;
    let rows:Vec<(i64,String)>=sqlx::query_as("SELECT i.position,c.data FROM life_review_inputs i JOIN life_captures c ON c.id=i.capture_id AND c.account_id=? WHERE i.review_id=? AND i.position>? ORDER BY i.position LIMIT ?")
        .bind(&identity.account_id).bind(&id).bind(input.after).bind(i64::from(input.page_size)+1).fetch_all(&mut *tx).await?;
    let mut items = Vec::new();
    let mut size = 0;
    let mut more = false;
    for (position, data) in rows {
        if items.len() == usize::from(input.page_size)
            || (!items.is_empty() && size + data.len() > PAGE_BUDGET)
        {
            more = true;
            break;
        }
        size += data.len();
        items.push(ReviewInput {
            position,
            capture: decode(&data)?,
        });
    }
    let next_after = if more {
        items.last().map(|value| value.position)
    } else {
        None
    };
    Ok(Json(ReviewInputs {
        items,
        through: review.input_through,
        next_after,
    }))
}

pub(super) async fn submit(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<ReviewDetail>, ApiError> {
    let input: ReviewSubmit = read(&body)?;
    if !life::valid_result(&input.result) {
        return Err(ApiError::invalid("invalid review result"));
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    if replay(
        &mut tx,
        &identity.account_id,
        &format!("review.result:{id}"),
        &input.request_id,
        &input,
    )
    .await?
    .is_some()
    {
        let detail = detail(&mut tx, &identity.account_id, &id).await?;
        if detail.review.status != ReviewStatus::Completed {
            return Err(conflict("LIFE_INPUT_CHANGED"));
        }
        completed_owner(&mut tx, &identity, &id, input.fence).await?;
        return Ok(Json(detail));
    }
    lease(&mut tx, &identity, &id, input.fence, Timestamp::now()).await?;
    valid_inputs(&mut tx, &identity.account_id, &id).await?;
    let sources: Vec<String> =
        sqlx::query_scalar("SELECT capture_id FROM life_review_inputs WHERE review_id=?")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await?;
    if input
        .result
        .facts
        .iter()
        .flat_map(|value| &value.source_ids)
        .chain(
            input
                .result
                .suggestions
                .iter()
                .flat_map(|value| &value.source_ids),
        )
        .any(|source| !sources.contains(source))
    {
        return Err(ApiError::invalid("review source is outside frozen inputs"));
    }
    for suggestion in &input.result.suggestions {
        let proposal = Proposal {
            id: super::id()?,
            review_id: id.clone(),
            action_id: suggestion.action_id.clone(),
            version: 1,
            status: ProposalStatus::Pending,
            action: suggestion.action.clone(),
        };
        sqlx::query("INSERT INTO life_proposals(id,account_id,review_id,action_id,generation,data,source_ids) VALUES(?,?,?,?,?,?,?)")
            .bind(&proposal.id).bind(&identity.account_id).bind(&id).bind(&proposal.action_id).bind(input.fence).bind(encode(&proposal)?).bind(encode(&suggestion.source_ids)?).execute(&mut *tx).await?;
    }
    let mut value = review(&mut tx, &identity.account_id, &id).await?;
    value.status = ReviewStatus::Completed;
    value.version += 1;
    value.updated_at = Timestamp::now();
    save_review(&mut tx, &identity.account_id, &value).await?;
    sqlx::query(
        "UPDATE life_reviews SET result=?,result_fingerprint=?,lease_until=NULL WHERE id=?",
    )
    .bind(encode(&input.result)?)
    .bind(fingerprint(&input.result)?)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE life_state SET processed_through=max(processed_through,?) WHERE account_id=?",
    )
    .bind(value.input_through)
    .bind(&identity.account_id)
    .execute(&mut *tx)
    .await?;
    remember(
        &mut tx,
        &identity.account_id,
        &format!("review.result:{id}"),
        &input.request_id,
        &input,
        &id,
    )
    .await?;
    audit(&mut tx, &identity, "life.review.completed", &id).await?;
    let output = detail(&mut tx, &identity.account_id, &id).await?;
    tx.commit().await?;
    Ok(Json(output))
}

pub(super) async fn fail(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Review>, ApiError> {
    let input: ReviewFail = read(&body)?;
    let now = Timestamp::now();
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    lease(&mut tx, &identity, &id, input.fence, now).await?;
    let mut value = review(&mut tx, &identity.account_id, &id).await?;
    value.status = if matches!(input.error_code, ReviewFailureCode::ExternalUnavailable)
        && value.attempt < life::MAX_ATTEMPTS
    {
        ReviewStatus::Queued
    } else {
        ReviewStatus::Failed
    };
    value.version += 1;
    value.updated_at = now;
    value.error_code = Some(
        match input.error_code {
            ReviewFailureCode::ExternalUnavailable => "EXTERNAL_UNAVAILABLE",
            ReviewFailureCode::InvalidResult => "INVALID_RESULT",
            ReviewFailureCode::Cancelled => "CANCELLED",
        }
        .into(),
    );
    save_review(&mut tx, &identity.account_id, &value).await?;
    sqlx::query("UPDATE life_reviews SET fence=fence+1,worker_id=NULL,lease_until=NULL,retry_after=? WHERE id=?")
        .bind(now.as_millis()+30_000).bind(&id).execute(&mut *tx).await?;
    audit(&mut tx, &identity, "life.review.failed", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn retry(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Review>, ApiError> {
    let input: Versioned = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let mut value = review(&mut tx, &identity.account_id, &id).await?;
    if is_selected(&mut tx, &identity.account_id, &id).await? {
        return Err(conflict("LIFE_REVIEW_NOT_RETRYABLE"));
    }
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    if !matches!(
        value.status,
        ReviewStatus::Failed | ReviewStatus::Invalidated
    ) {
        return Err(conflict("LIFE_REVIEW_NOT_RETRYABLE"));
    }
    if value.status == ReviewStatus::Failed && value.attempt >= life::MAX_ATTEMPTS {
        return Err(conflict("LIFE_RETRY_EXHAUSTED"));
    }
    if value.status == ReviewStatus::Invalidated {
        value.attempt = 0;
    }
    value.status = ReviewStatus::Queued;
    value.version += 1;
    value.updated_at = Timestamp::now();
    value.error_code = None;
    save_review(&mut tx, &identity.account_id, &value).await?;
    sqlx::query("UPDATE life_reviews SET fence=fence+1,worker_id=NULL,lease_until=NULL,retry_after=0,result=NULL,result_fingerprint=NULL WHERE id=?")
        .bind(&id).execute(&mut *tx).await?;
    audit(&mut tx, &identity, "life.review.retried", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn check_sources(
    tx: &mut Tx<'_>,
    account: &str,
    id: &str,
) -> Result<(), ApiError> {
    valid_inputs(tx, account, id).await
}

pub(super) async fn is_selected(
    tx: &mut Tx<'_>,
    account: &str,
    id: &str,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT slot_key GLOB 'selected:*' FROM life_reviews WHERE account_id=? AND id=?",
    )
    .bind(account)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false))
}
