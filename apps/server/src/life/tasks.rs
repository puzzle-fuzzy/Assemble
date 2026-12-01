use super::{
    ApiError, Identity, PAGE_BUDGET, Proposal, ProposalStatus, ReviewStatus, Shared, Timestamp, Tx,
    audit, conflict, decode, encode, id, proposal, read, remember, replay, revalidate, review,
    reviews, save_proposal,
};
use assemble_protocol::life::{
    LifeAction, ProposalApplied, ProposalApply, Task, TaskContent, TaskCreate, TaskList,
    TaskStatus, TaskUpdate, valid_task,
};
use assemble_protocol::schedule::Versioned;
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};

async fn task(tx: &mut Tx<'_>, account: &str, id: &str) -> Result<Task, ApiError> {
    let data: String =
        sqlx::query_scalar("SELECT data FROM life_tasks WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    decode(&data)
}

async fn insert(
    tx: &mut Tx<'_>,
    identity: &Identity,
    content: TaskContent,
    now: Timestamp,
) -> Result<Task, ApiError> {
    if !valid_task(&content) {
        return Err(ApiError::invalid("invalid task content"));
    }
    let value = Task {
        id: id()?,
        version: 1,
        status: TaskStatus::Open,
        content,
        created_at: now,
        updated_at: now,
    };
    sqlx::query("INSERT INTO life_tasks(id,account_id,data) VALUES(?,?,?)")
        .bind(&value.id)
        .bind(&identity.account_id)
        .bind(encode(&value)?)
        .execute(&mut **tx)
        .await?;
    audit(tx, identity, "life.task.created", &value.id).await?;
    Ok(value)
}

pub(super) async fn list(
    State(state): State<Shared>,
    identity: Identity,
) -> Result<Json<TaskList>, ApiError> {
    let mut tx = state.pool.begin().await?;
    revalidate(&mut tx, &identity).await?;
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT data FROM life_tasks WHERE account_id=? ORDER BY rowid DESC")
            .bind(&identity.account_id)
            .fetch_all(&mut *tx)
            .await?;
    if rows.iter().map(String::len).sum::<usize>() > 7 * PAGE_BUDGET {
        return Err(conflict("LIFE_TASK_LIST_TOO_LARGE"));
    }
    Ok(Json(TaskList {
        items: rows
            .iter()
            .map(|data| decode(data))
            .collect::<Result<_, _>>()?,
    }))
}

pub(super) async fn create(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<Json<Task>, ApiError> {
    let input: TaskCreate = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    if let Some(id) = replay(
        &mut tx,
        &identity.account_id,
        "task.create",
        &input.request_id,
        &input,
    )
    .await?
    {
        return Ok(Json(task(&mut tx, &identity.account_id, &id).await?));
    }
    let value = insert(&mut tx, &identity, input.content.clone(), Timestamp::now()).await?;
    remember(
        &mut tx,
        &identity.account_id,
        "task.create",
        &input.request_id,
        &input,
        &value.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn update(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Task>, ApiError> {
    let input: TaskUpdate = read(&body)?;
    if !valid_task(&input.content) {
        return Err(ApiError::invalid("invalid task content"));
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let mut value = task(&mut tx, &identity.account_id, &id).await?;
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    value.version += 1;
    value.content = input.content;
    value.status = input.status;
    value.updated_at = Timestamp::now();
    sqlx::query("UPDATE life_tasks SET data=? WHERE account_id=? AND id=?")
        .bind(encode(&value)?)
        .bind(&identity.account_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &identity, "life.task.updated", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}

pub(super) async fn remove(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let input: Versioned = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let value = task(&mut tx, &identity.account_id, &id).await?;
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    sqlx::query("DELETE FROM life_tasks WHERE account_id=? AND id=?")
        .bind(&identity.account_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &identity, "life.task.deleted", &id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn applied(
    tx: &mut Tx<'_>,
    account: &str,
    value: Proposal,
) -> Result<ProposalApplied, ApiError> {
    let (resource_kind, resource_id): (String, String) = sqlx::query_as(
        "SELECT resource_kind,resource_id FROM life_proposals WHERE account_id=? AND id=?",
    )
    .bind(account)
    .bind(&value.id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(ProposalApplied {
        proposal: value,
        resource_kind,
        resource_id,
    })
}

async fn apply_action(
    tx: &mut Tx<'_>,
    identity: &Identity,
    action: &LifeAction,
    now: Timestamp,
) -> Result<(&'static str, String), ApiError> {
    Ok(match action {
        LifeAction::Task(content) => {
            let task = insert(tx, identity, content.clone(), now).await?;
            ("task", task.id)
        }
        LifeAction::Reminder(content) => {
            let resource = super::id()?;
            crate::planner::reminders::insert_in_tx(
                tx,
                &resource,
                identity,
                content,
                now.as_millis(),
            )
            .await?;
            audit(tx, identity, "reminder.created", &resource).await?;
            ("reminder", resource)
        }
        LifeAction::Schedule(content) => {
            let resource = super::id()?;
            crate::planner::schedules::insert_in_tx(
                tx,
                &resource,
                identity,
                content,
                now.as_millis(),
            )
            .await?;
            audit(tx, identity, "schedule.created", &resource).await?;
            ("schedule", resource)
        }
    })
}

pub(super) async fn apply(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<ProposalApplied>, ApiError> {
    let input: ProposalApply = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let operation = format!("proposal.apply:{id}");
    let replayed = replay(
        &mut tx,
        &identity.account_id,
        &operation,
        &input.request_id,
        &input,
    )
    .await?
    .is_some();
    let mut value = proposal(&mut tx, &identity.account_id, &id).await?;
    if value.status == ProposalStatus::Applied {
        let original: i64 =
            sqlx::query_scalar("SELECT applied_version FROM life_proposals WHERE id=?")
                .bind(&id)
                .fetch_one(&mut *tx)
                .await?;
        if !replayed && input.version != original && input.version != value.version {
            return Err(crate::planner::version_conflict());
        }
        return Ok(Json(applied(&mut tx, &identity.account_id, value).await?));
    }
    if replayed || value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    if value.status != ProposalStatus::Pending {
        return Err(conflict("LIFE_PROPOSAL_NOT_PENDING"));
    }
    let parent = review(&mut tx, &identity.account_id, &value.review_id).await?;
    if parent.status != ReviewStatus::Completed {
        return Err(conflict("LIFE_INPUT_CHANGED"));
    }
    reviews::check_sources(&mut tx, &identity.account_id, &value.review_id).await?;
    let now = Timestamp::now();
    let (kind, resource) = apply_action(&mut tx, &identity, &value.action, now).await?;
    value.status = ProposalStatus::Applied;
    value.version += 1;
    save_proposal(&mut tx, &identity.account_id, &value).await?;
    sqlx::query(
        "UPDATE life_proposals SET resource_kind=?,resource_id=?,applied_version=? WHERE id=?",
    )
    .bind(kind)
    .bind(&resource)
    .bind(input.version)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    remember(
        &mut tx,
        &identity.account_id,
        &operation,
        &input.request_id,
        &input,
        &id,
    )
    .await?;
    audit(&mut tx, &identity, "life.proposal.applied", &id).await?;
    tx.commit().await?;
    if kind != "task" {
        crate::planner::publish(&state.hub, &state.pool, &identity.account_id).await;
    }
    Ok(Json(ProposalApplied {
        proposal: value,
        resource_kind: kind.into(),
        resource_id: resource,
    }))
}

pub(super) async fn dismiss(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Proposal>, ApiError> {
    let input: ProposalApply = read(&body)?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate(&mut tx, &identity).await?;
    let operation = format!("proposal.dismiss:{id}");
    let replayed = replay(
        &mut tx,
        &identity.account_id,
        &operation,
        &input.request_id,
        &input,
    )
    .await?
    .is_some();
    let mut value = proposal(&mut tx, &identity.account_id, &id).await?;
    if replayed && value.status == ProposalStatus::Dismissed {
        return Ok(Json(value));
    }
    if value.version != input.version {
        return Err(crate::planner::version_conflict());
    }
    if value.status != ProposalStatus::Pending {
        return Err(conflict("LIFE_PROPOSAL_NOT_PENDING"));
    }
    value.status = ProposalStatus::Dismissed;
    value.version += 1;
    save_proposal(&mut tx, &identity.account_id, &value).await?;
    remember(
        &mut tx,
        &identity.account_id,
        &operation,
        &input.request_id,
        &input,
        &id,
    )
    .await?;
    audit(&mut tx, &identity, "life.proposal.dismissed", &id).await?;
    tx.commit().await?;
    Ok(Json(value))
}
