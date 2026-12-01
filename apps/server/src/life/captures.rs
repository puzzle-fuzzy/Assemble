use super::{
    ApiError, Capture, Identity, PAGE_BUDGET, Shared, Timestamp, Tx, audit, capture, conflict,
    decode, encode, id, invalidate, next_sequence, read, remember, replay, revalidate, revision,
};
use assemble_protocol::life::{
    CaptureCreate, CapturePage, CaptureQuery, CaptureUpdate, TIMEZONE, valid_text,
};
use assemble_protocol::schedule::Versioned;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};

pub(super) async fn create(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<Json<Capture>, ApiError> {
    let input: CaptureCreate = read(&body)?;
    if !valid_text(&input.text) || input.timezone != TIMEZONE {
        return Err(ApiError::invalid("invalid capture content"));
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    if let Some(id) = replay(
        &mut tx,
        &identity.account_id,
        "capture.create",
        &input.request_id,
        &input,
    )
    .await?
    {
        return Ok(Json(
            capture(&mut tx, &identity.account_id, &id, false).await?,
        ));
    }
    let now = Timestamp::now();
    let value = Capture {
        id: id()?,
        version: 1,
        sequence: next_sequence(&mut tx, &identity.account_id).await?,
        text: input.text.clone(),
        recorded_at: input.recorded_at,
        occurred_at: input.occurred_at,
        timezone: input.timezone.clone(),
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    sqlx::query("INSERT INTO life_captures(id,account_id,version,sequence,data) VALUES(?,?,?,?,?)")
        .bind(&value.id)
        .bind(&identity.account_id)
        .bind(value.version)
        .bind(value.sequence)
        .bind(encode(&value)?)
        .execute(&mut *tx)
        .await?;
    remember(
        &mut tx,
        &identity.account_id,
        "capture.create",
        &input.request_id,
        &input,
        &value.id,
    )
    .await?;
    audit(&mut tx, &identity, "life.capture.created", &value.id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn get(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
) -> Result<Json<Capture>, ApiError> {
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    Ok(Json(
        capture(&mut tx, &identity.account_id, &id, false).await?,
    ))
}

async fn save(tx: &mut Tx<'_>, identity: &Identity, value: &Capture) -> Result<(), ApiError> {
    sqlx::query("UPDATE life_captures SET data=?,version=?,sequence=?,deleted_at=? WHERE account_id=? AND id=?")
        .bind(encode(value)?).bind(value.version).bind(value.sequence).bind(value.deleted_at.map(Timestamp::as_millis))
        .bind(&identity.account_id).bind(&value.id).execute(&mut **tx).await?;
    invalidate(tx, &identity.account_id, &value.id).await
}

pub(super) async fn update(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Capture>, ApiError> {
    let input: CaptureUpdate = read(&body)?;
    if !valid_text(&input.text) {
        return Err(ApiError::invalid("invalid capture content"));
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let mut value = capture(&mut tx, &identity.account_id, &id, false).await?;
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    value.version += 1;
    value.sequence = next_sequence(&mut tx, &identity.account_id).await?;
    value.text = input.text;
    value.occurred_at = input.occurred_at;
    value.updated_at = Timestamp::now();
    save(&mut tx, &identity, &value).await?;
    audit(&mut tx, &identity, "life.capture.updated", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn remove(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Capture>, ApiError> {
    let input: Versioned = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let mut value = capture(&mut tx, &identity.account_id, &id, true).await?;
    if value.deleted_at.is_some()
        && (input.version == value.version || input.version == value.version - 1)
    {
        return Ok(Json(value));
    }
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    value.version += 1;
    value.sequence = next_sequence(&mut tx, &identity.account_id).await?;
    value.text.clear();
    value.updated_at = Timestamp::now();
    value.deleted_at = Some(value.updated_at);
    save(&mut tx, &identity, &value).await?;
    audit(&mut tx, &identity, "life.capture.deleted", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn list(
    State(state): State<Shared>,
    identity: Identity,
    Query(input): Query<CaptureQuery>,
) -> Result<Json<CapturePage>, ApiError> {
    if input.after < 0 || !(1..=100).contains(&input.page_size) {
        return Err(ApiError::invalid("invalid capture page"));
    }
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    let current = revision(&mut tx, &identity.account_id).await?;
    let through = input.through.unwrap_or(current);
    if through != current {
        return Err(conflict("LIFE_CURSOR_STALE"));
    }
    if input.after > through {
        return Err(ApiError::invalid("invalid capture cutoff"));
    }
    let rows:Vec<String>=sqlx::query_scalar("SELECT data FROM life_captures WHERE account_id=? AND sequence>? AND sequence<=? ORDER BY sequence LIMIT ?")
        .bind(&identity.account_id).bind(input.after).bind(through).bind(i64::from(input.page_size)+1).fetch_all(&mut *tx).await?;
    let mut items = Vec::new();
    let mut size = 0;
    let mut more = false;
    for data in rows {
        if items.len() == usize::from(input.page_size)
            || (!items.is_empty() && size + data.len() > PAGE_BUDGET)
        {
            more = true;
            break;
        }
        size += data.len();
        items.push(decode::<Capture>(&data)?);
    }
    let next_after = if more {
        items.last().map(|item| item.sequence)
    } else {
        None
    };
    Ok(Json(CapturePage {
        items,
        through,
        next_after,
    }))
}
