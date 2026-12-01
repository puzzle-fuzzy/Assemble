//! 指定来源的日期回顾独立保存；不领取执行租约，也不消费全局增量水位。
use assemble_protocol::life::{
    Review, ReviewDetail, ReviewSaveSelected, ReviewStatus, valid_selected_review,
};
use axum::{Json, body::Bytes, extract::State};
use chrono::{DateTime, NaiveDate, Utc};

use super::{
    ApiError, Identity, Shared, Timestamp, Tx, audit, conflict, encode, fingerprint, id, read,
    remember, replay, revalidate, reviews,
};

fn due_at(slot_date: &str, now: Timestamp) -> Result<Timestamp, ApiError> {
    let today = DateTime::<Utc>::from_timestamp_millis(now.as_millis() + 8 * 3_600_000)
        .ok_or_else(|| ApiError::invalid("invalid selected review date"))?
        .date_naive();
    let date = NaiveDate::parse_from_str(slot_date, "%Y-%m-%d")
        .map_err(|_| ApiError::invalid("invalid selected review date"))?;
    if date > today {
        return Err(ApiError::invalid(
            "future selected review date is not allowed",
        ));
    }
    let millis = date
        .and_hms_opt(10, 0, 0)
        .ok_or_else(|| ApiError::invalid("invalid selected review date"))?
        .and_utc()
        .timestamp_millis();
    Timestamp::from_millis(millis).ok_or_else(|| ApiError::invalid("invalid selected review date"))
}

async fn verify_selected_sources(
    tx: &mut Tx<'_>,
    identity: &Identity,
    input: &ReviewSaveSelected,
) -> Result<(), ApiError> {
    for source in &input.sources {
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT version FROM life_captures WHERE account_id=? AND id=? AND deleted_at IS NULL",
        )
        .bind(&identity.account_id)
        .bind(&source.id)
        .fetch_optional(&mut **tx)
        .await?;
        let current = current.ok_or_else(ApiError::not_found)?;
        if current != source.version {
            return Err(conflict("LIFE_INPUT_CHANGED"));
        }
    }
    Ok(())
}

async fn insert(
    tx: &mut Tx<'_>,
    identity: &Identity,
    input: &ReviewSaveSelected,
    now: Timestamp,
    due: Timestamp,
) -> Result<String, ApiError> {
    let review = Review {
        id: id()?,
        version: 1,
        slot_date: input.slot_date.clone(),
        manual: true,
        due_at: due,
        status: ReviewStatus::Completed,
        attempt: 0,
        input_through: 0,
        created_at: now,
        updated_at: now,
        error_code: None,
    };
    sqlx::query("INSERT INTO life_reviews(id,account_id,slot_date,slot_key,status,data,result,result_fingerprint) VALUES(?,?,?,?,'completed',?,?,?)")
        .bind(&review.id).bind(&identity.account_id).bind(&input.slot_date).bind(format!("selected:{}",input.request_id))
        .bind(encode(&review)?).bind(encode(&input.result)?).bind(fingerprint(&input.result)?).execute(&mut **tx).await?;
    for (index, source) in input.sources.iter().enumerate() {
        sqlx::query(
            "INSERT INTO life_review_inputs(review_id,capture_id,version,position) VALUES(?,?,?,?)",
        )
        .bind(&review.id)
        .bind(&source.id)
        .bind(source.version)
        .bind(
            i64::try_from(index)
                .map_err(|_| ApiError::internal("too many selected review inputs"))?
                + 1,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(review.id)
}

pub(super) async fn save(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<Json<ReviewDetail>, ApiError> {
    let input: ReviewSaveSelected = read(&body)?;
    if !valid_selected_review(&input) {
        return Err(ApiError::invalid("invalid selected review"));
    }
    let now = Timestamp::now();
    let due = due_at(&input.slot_date, now)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    if let Some(prior) = replay(
        &mut tx,
        &identity.account_id,
        "review.selected.save",
        &input.request_id,
        &input,
    )
    .await?
    {
        let output = reviews::detail(&mut tx, &identity.account_id, &prior).await?;
        if !reviews::is_selected(&mut tx, &identity.account_id, &prior).await?
            || output.review.status != ReviewStatus::Completed
        {
            return Err(conflict("LIFE_INPUT_CHANGED"));
        }
        reviews::check_sources(&mut tx, &identity.account_id, &prior).await?;
        return Ok(Json(output));
    }
    verify_selected_sources(&mut tx, &identity, &input).await?;
    let id = insert(&mut tx, &identity, &input, now, due).await?;
    remember(
        &mut tx,
        &identity.account_id,
        "review.selected.save",
        &input.request_id,
        &input,
        &id,
    )
    .await?;
    audit(&mut tx, &identity, "life.review.saved", &id).await?;
    let output = reviews::detail(&mut tx, &identity.account_id, &id).await?;
    tx.commit().await?;
    Ok(Json(output))
}
