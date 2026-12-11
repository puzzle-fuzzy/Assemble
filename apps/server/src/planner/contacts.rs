//! 联系人与日程关联按账户隔离；关系在独立表里，旧客户端修改标题不会清空它们。

use std::collections::{HashMap, HashSet};

use assemble_protocol::contacts::{
    Contact, ContactCreate, ScheduleParticipants, SetScheduleParticipants,
};
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::Schedule;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use sqlx::{QueryBuilder, Sqlite, SqliteConnection, Transaction};

use super::{publish, revalidate_write, schedules, version_conflict};
use crate::auth::Identity;
use crate::error::ApiError;
use crate::http::{Shared, read_json};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/v1/planner/contacts", get(list).post(create))
        .route("/v1/schedules/{id}/participants", get(read).put(write))
        .layer(middleware::from_fn(private_response))
}

async fn private_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) async fn require_contact(
    connection: &mut SqliteConnection,
    account: &str,
    id: &str,
) -> Result<Contact, ApiError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT id,name FROM planner_contacts WHERE account_id=? AND id=?")
            .bind(account)
            .bind(id)
            .fetch_optional(connection)
            .await?;
    row.map(|(id, name)| Contact { id, name })
        .ok_or_else(ApiError::not_found)
}

async fn list(
    State(state): State<Shared>,
    identity: Identity,
) -> Result<Json<Vec<Contact>>, ApiError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,name FROM planner_contacts WHERE account_id=? ORDER BY name,id")
            .bind(&identity.account_id)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, name)| Contact { id, name })
            .collect(),
    ))
}

async fn create(
    State(state): State<Shared>,
    identity: Identity,
    body: Bytes,
) -> Result<(StatusCode, Json<Contact>), ApiError> {
    let input: ContactCreate = read_json(&body)?;
    let input = input
        .cleaned()
        .ok_or_else(|| ApiError::invalid("invalid contact name"))?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate_write(&mut *tx, &identity).await?;
    let existing: Option<(String, String)> =
        sqlx::query_as("SELECT id,name FROM planner_contacts WHERE account_id=? AND name=?")
            .bind(&identity.account_id)
            .bind(&input.name)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((id, name)) = existing {
        tx.commit().await?;
        return Ok((StatusCode::OK, Json(Contact { id, name })));
    }
    let id = crate::secrets::random_id()
        .map_err(|_| ApiError::internal("contact identifier unavailable"))?;
    sqlx::query("INSERT INTO planner_contacts(account_id,id,name) VALUES(?,?,?)")
        .bind(&identity.account_id)
        .bind(&id)
        .bind(&input.name)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &identity, "contact.created", &id).await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(Contact {
            id,
            name: input.name,
        }),
    ))
}

async fn read(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
) -> Result<Json<ScheduleParticipants>, ApiError> {
    let mut tx = state.pool.begin().await?;
    let row = schedules::load(&mut *tx, &identity.account_id, &id).await?;
    let mut contacts =
        participants_for(&mut tx, &identity.account_id, std::slice::from_ref(&id)).await?;
    let result = ScheduleParticipants {
        version: row.version,
        contacts: contacts.remove(&id).unwrap_or_default(),
    };
    tx.commit().await?;
    Ok(Json(result))
}

async fn write(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<ScheduleParticipants>, ApiError> {
    let input: SetScheduleParticipants = read_json(&body)?;
    if !input.valid() {
        return Err(ApiError::invalid("invalid schedule participants"));
    }
    let mut seen = HashSet::new();
    let ids: Vec<_> = input
        .contact_ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect();
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    revalidate_write(&mut *tx, &identity).await?;
    let row = schedules::load(&mut *tx, &identity.account_id, &id).await?;
    if row.version != input.version {
        return Err(version_conflict());
    }
    let mut saved =
        participants_for(&mut tx, &identity.account_id, std::slice::from_ref(&id)).await?;
    let saved = saved.remove(&id).unwrap_or_default();
    // 先核版本再比有序名单：旧版本不能借同内容绕过冲突，重试当前名单不制造新修订或审计。
    if saved.iter().map(|contact| &contact.id).eq(ids.iter()) {
        tx.commit().await?;
        return Ok(Json(ScheduleParticipants {
            version: row.version,
            contacts: saved,
        }));
    }
    let version = row
        .version
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("schedule version exhausted"))?;
    let mut contacts = Vec::with_capacity(ids.len());
    for contact_id in &ids {
        contacts.push(require_contact(&mut tx, &identity.account_id, contact_id).await?);
    }
    sqlx::query("DELETE FROM schedule_participants WHERE account_id=? AND schedule_id=?")
        .bind(&identity.account_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    for (position, contact_id) in ids.iter().enumerate() {
        sqlx::query("INSERT INTO schedule_participants(account_id,schedule_id,contact_id,position) VALUES(?,?,?,?)")
            .bind(&identity.account_id).bind(&id).bind(contact_id)
            .bind(i64::try_from(position).map_err(|_| ApiError::invalid("too many schedule participants"))?)
            .execute(&mut *tx).await?;
    }
    // 只改版本与更新时间，既有触发器在同一事务推进 planner_revision，标题等内容保持原样。
    sqlx::query("UPDATE schedules SET version=?,updated_at=? WHERE account_id=? AND id=?")
        .bind(version)
        .bind(Timestamp::now().as_millis())
        .bind(&identity.account_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &identity, "schedule.participants_updated", &id).await?;
    tx.commit().await?;
    publish(&state.hub, &state.pool, &identity.account_id).await;
    Ok(Json(ScheduleParticipants { version, contacts }))
}

async fn audit(
    tx: &mut Transaction<'_, Sqlite>,
    identity: &Identity,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO audit_log(account_id,device_id,source_kind,action,target,created_at) VALUES(?,?,'device',?,?,?)")
        .bind(&identity.account_id).bind(&identity.device_id).bind(action).bind(target)
        .bind(Timestamp::now().as_millis()).execute(&mut **tx).await?;
    Ok(())
}

/// 仅查询当前页涉及的系列，重复场次共享一次读取；顺序来自独立关系的 position。
pub(super) async fn participants_for(
    connection: &mut SqliteConnection,
    account: &str,
    ids: &[String],
) -> Result<HashMap<String, Vec<Contact>>, sqlx::Error> {
    let mut result: HashMap<String, Vec<Contact>> = HashMap::new();
    if ids.is_empty() {
        return Ok(result);
    }
    let mut seen = HashSet::new();
    let mut sql = QueryBuilder::<Sqlite>::new(
        "SELECT sp.schedule_id,c.id,c.name FROM schedule_participants sp JOIN planner_contacts c ON c.account_id=sp.account_id AND c.id=sp.contact_id WHERE sp.account_id=",
    );
    sql.push_bind(account).push(" AND sp.schedule_id IN (");
    let mut separated = sql.separated(",");
    for id in ids {
        if seen.insert(id) {
            separated.push_bind(id);
        }
    }
    separated.push_unseparated(") ORDER BY sp.schedule_id,sp.position");
    let rows: Vec<(String, String, String)> = sql.build_query_as().fetch_all(connection).await?;
    for (schedule_id, id, name) in rows {
        result
            .entry(schedule_id)
            .or_default()
            .push(Contact { id, name });
    }
    Ok(result)
}

pub(super) async fn fill_schedules(
    connection: &mut SqliteConnection,
    account: &str,
    schedules: &mut [Schedule],
) -> Result<(), sqlx::Error> {
    let ids: Vec<_> = schedules
        .iter()
        .map(|schedule| schedule.id.clone())
        .collect();
    let contacts = participants_for(connection, account, &ids).await?;
    for schedule in schedules {
        schedule.participants = contacts.get(&schedule.id).cloned().unwrap_or_default();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn identical_ordered_participants_are_a_noop_but_old_versions_still_conflict() {
        let directory = tempfile::tempdir().unwrap();
        let mut server = crate::http::TestServer::start_default(directory.path())
            .await
            .unwrap();
        let state = server.state.clone();
        sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at) VALUES('owner','contacts-noop','Fixture','synthetic-test-hash',1)")
            .execute(&state.pool).await.unwrap();
        sqlx::query("INSERT INTO devices(id,account_id,name,platform,token_hash,created_at) VALUES('test-device','owner','Fixture','macos',?,1)")
            .bind("0".repeat(64)).execute(&state.pool).await.unwrap();
        sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) VALUES('schedule','owner','观看《悲惨世界》',1,'none','upcoming',1,'Fixture',1,1)")
            .execute(&state.pool).await.unwrap();
        for id in ["first", "second"] {
            sqlx::query("INSERT INTO planner_contacts(account_id,id,name) VALUES('owner',?,?)")
                .bind(id)
                .bind(id)
                .execute(&state.pool)
                .await
                .unwrap();
        }
        let identity = Identity {
            account_id: "owner".into(),
            device_id: "test-device".into(),
            device_name: "Fixture".into(),
        };
        let body = |version, contacts: &[&str]| {
            Bytes::from(
                serde_json::to_vec(&SetScheduleParticipants {
                    version,
                    contact_ids: contacts.iter().map(|id| (*id).to_owned()).collect(),
                })
                .unwrap(),
            )
        };
        let Json(initial) = write(
            State(state.clone()),
            identity.clone(),
            Path("schedule".into()),
            body(1, &["second", "first"]),
        )
        .await
        .unwrap();
        let snapshot = "SELECT s.version,s.updated_at,a.planner_revision,(SELECT count(*) FROM audit_log) FROM schedules s JOIN accounts a ON a.id=s.account_id WHERE s.id='schedule'";
        let before: (i64, i64, i64, i64) = sqlx::query_as(snapshot)
            .fetch_one(&state.pool)
            .await
            .unwrap();
        let Json(unchanged) = write(
            State(state.clone()),
            identity.clone(),
            Path("schedule".into()),
            body(initial.version, &["second", "second", "first"]),
        )
        .await
        .unwrap();
        assert_eq!(initial, unchanged);
        let after: (i64, i64, i64, i64) = sqlx::query_as(snapshot)
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert_eq!(before, after);
        let stale = write(
            State(state.clone()),
            identity.clone(),
            Path("schedule".into()),
            body(1, &["second", "first"]),
        )
        .await
        .unwrap_err();
        assert_eq!(stale.status, StatusCode::CONFLICT);
        let Json(reordered) = write(
            State(state.clone()),
            identity,
            Path("schedule".into()),
            body(initial.version, &["first", "second"]),
        )
        .await
        .unwrap();
        assert_eq!(reordered.version, initial.version + 1);
        assert_eq!(reordered.contacts[0].id, "first");
        server.stop().await;
        state.pool.close().await;
    }

    #[tokio::test]
    async fn relation_keys_bind_both_ends_and_batch_reads_keep_order_without_duplicates() {
        let directory = tempfile::tempdir().unwrap();
        let pool = crate::db::open(directory.path()).await.unwrap();
        for account in ["owner", "other"] {
            sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at) VALUES(?,?,?,'synthetic-test-hash',1)")
                .bind(account).bind(account).bind(account).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) VALUES(?,?,'观看《悲惨世界》',1,'none','upcoming',1,'Test',1,1)")
                .bind(format!("schedule-{account}")).bind(account).execute(&pool).await.unwrap();
            for (id, name) in [("first", "先到"), ("second", "后到")] {
                sqlx::query("INSERT INTO planner_contacts(account_id,id,name) VALUES(?,?,?)")
                    .bind(account)
                    .bind(format!("{id}-{account}"))
                    .bind(name)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        let insert = "INSERT INTO schedule_participants(account_id,schedule_id,contact_id,position) VALUES(?,?,?,?)";
        for (schedule, contact) in [
            ("schedule-other", "first-owner"),
            ("schedule-owner", "first-other"),
        ] {
            assert!(
                sqlx::query(insert)
                    .bind("owner")
                    .bind(schedule)
                    .bind(contact)
                    .bind(0)
                    .execute(&pool)
                    .await
                    .is_err()
            );
        }
        for (position, id) in [(0, "second-owner"), (1, "first-owner")] {
            sqlx::query(insert)
                .bind("owner")
                .bind("schedule-owner")
                .bind(id)
                .bind(position)
                .execute(&pool)
                .await
                .unwrap();
        }
        let mut connection = pool.acquire().await.unwrap();
        let ids = vec!["schedule-owner".to_owned(), "schedule-owner".to_owned()];
        let listed = participants_for(&mut connection, "owner", &ids)
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed["schedule-owner"]
                .iter()
                .map(|contact| contact.id.as_str())
                .collect::<Vec<_>>(),
            ["second-owner", "first-owner"]
        );
        assert!(
            participants_for(&mut connection, "other", &ids)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            participants_for(&mut connection, "owner", &[])
                .await
                .unwrap()
                .is_empty()
        );
    }
}
