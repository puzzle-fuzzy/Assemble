//! 创建项目和切换版本与操作记录在同一事务中提交。
use super::{Config, check_id, configured, new_id, storage_root, upload};
use crate::{
    admin::{Admin, AdminWrite, verify_writer_in},
    auth::{Identity, WebSession},
    error::ApiError,
    http::Shared,
};
use assemble_protocol::{
    primitives::Timestamp,
    sites::{
        Create, History, Listing, Publish, Site, Unpublish, Version, VersionHistory, VersionSummary,
    },
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, put},
};
use sqlx::{Connection as _, Sqlite, Transaction, pool::PoolConnection};

#[derive(sqlx::FromRow)]
struct SiteRow {
    id: String,
    slug: String,
    revision: i64,
    live_version_id: Option<String>,
}

#[derive(sqlx::FromRow)]
pub(super) struct VersionRow {
    pub id: String,
    pub preview_key: String,
    pub created_at: i64,
    pub size: i64,
    pub file_count: u32,
    pub spa: bool,
    pub first_published_at: Option<i64>,
    pub inspection: String,
}

impl SiteRow {
    fn view(self, config: &Config) -> Result<Site, ApiError> {
        let live_url = self.live_version_id.as_ref().map(|_| {
            config
                .origin
                .join(&format!("/sites/{}/", self.slug))
                .to_string()
        });
        Ok(Site {
            id: self.id,
            slug: self.slug,
            live_version_id: self.live_version_id,
            live_url,
            revision: u64::try_from(self.revision)
                .map_err(|_| ApiError::internal("invalid site revision"))?,
        })
    }
}

impl VersionRow {
    fn summary(self) -> Result<VersionSummary, ApiError> {
        let created_at = Timestamp::from_millis(self.created_at)
            .ok_or_else(|| ApiError::internal("invalid site version time"))?;
        Ok(VersionSummary {
            id: self.id,
            created_at,
            spa: self.spa,
            file_count: self.file_count,
            size: u64::try_from(self.size)
                .map_err(|_| ApiError::internal("invalid site version size"))?,
            was_published: self.first_published_at.is_some(),
        })
    }

    pub(super) fn view(self, config: &Config) -> Result<Version, ApiError> {
        let preview_url = config
            .origin
            .join(&format!("/preview/{}/", self.preview_key))
            .to_string();
        let inspection = serde_json::from_str(&self.inspection)
            .map_err(|_| ApiError::internal("invalid site inspection"))?;
        let VersionSummary {
            id,
            created_at,
            size,
            file_count,
            spa,
            was_published,
        } = self.summary()?;
        Ok(Version {
            id,
            created_at,
            size,
            file_count,
            spa,
            preview_url,
            was_published,
            inspection,
        })
    }
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/v1/admin/sites", get(list).post(create))
        .route(
            "/v1/admin/sites/{id}/publication",
            put(publish).delete(unpublish),
        )
        .route(
            "/v1/admin/sites/{id}/versions/{version}",
            delete(remove_version),
        )
        .layer(DefaultBodyLimit::max(8 * 1024))
        .route(
            "/v1/admin/sites/{id}/versions",
            get(history).post(upload::upload),
        )
}

pub(crate) fn device_routes() -> Router<Shared> {
    Router::new()
        .route("/v1/sites", get(device_list))
        .route("/v1/sites/{id}/versions", get(device_history))
        .route("/v1/sites/{id}/publication", put(device_publish))
        .layer(DefaultBodyLimit::max(8 * 1024))
        .layer(middleware::from_fn(private))
}

async fn private(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn no_device_scope() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
        "this device has no static publication authorization",
    )
}

async fn device_allowed(state: &Shared, identity: &Identity) -> Result<(), ApiError> {
    let config = configured(state)?;
    if config.operator_device.as_deref() != Some(&identity.device_id) {
        return Err(no_device_scope());
    }
    let mut tx = state.pool.begin().await?;
    verify_device(&mut tx, identity).await
}

async fn verify_device(
    tx: &mut Transaction<'_, Sqlite>,
    identity: &Identity,
) -> Result<(), ApiError> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.account_id
         WHERE d.id=? AND a.id=? AND a.is_super_admin=1 AND a.email_verified_at IS NOT NULL
         AND a.email IS NOT NULL AND a.suspended_at IS NULL)",
    )
    .bind(&identity.device_id)
    .bind(&identity.account_id)
    .fetch_one(&mut **tx)
    .await?;
    if !allowed {
        return Err(no_device_scope());
    }
    Ok(())
}

async fn device_list(
    State(state): State<Shared>,
    identity: Identity,
) -> Result<Json<Listing>, ApiError> {
    device_allowed(&state, &identity).await?;
    Ok(Json(listing(&state).await?))
}

async fn device_history(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
) -> Result<Json<VersionHistory>, ApiError> {
    device_allowed(&state, &identity).await?;
    let versions = version_rows(&state, &id)
        .await?
        .into_iter()
        .map(VersionRow::summary)
        .collect::<Result<_, _>>()?;
    Ok(Json(VersionHistory { versions }))
}

async fn device_publish(
    State(state): State<Shared>,
    identity: Identity,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Site>, ApiError> {
    device_allowed(&state, &identity).await?;
    let input: Publish = crate::http::read_json(&body)?;
    check_id(&input.version_id)?;
    Ok(Json(
        change(
            &state,
            Actor::Device(&identity),
            &id,
            input.revision,
            Some(&input.version_id),
        )
        .await?,
    ))
}

enum Actor<'a> {
    Browser(&'a WebSession),
    Device(&'a Identity),
}

pub(super) async fn durable_connection(state: &Shared) -> Result<PoolConnection<Sqlite>, ApiError> {
    let mut connection = state.pool.acquire().await?;
    // 版本目录的变动跨越 SQLite 和文件系统，回执后版本记录不能因断电回退。
    connection.close_on_drop();
    sqlx::query("PRAGMA synchronous = FULL")
        .execute(&mut *connection)
        .await?;
    Ok(connection)
}

pub(super) fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 63
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

async fn list(State(state): State<Shared>, _: Admin) -> Result<Json<Listing>, ApiError> {
    Ok(Json(listing(&state).await?))
}

async fn listing(state: &Shared) -> Result<Listing, ApiError> {
    let Some(config) = &state.config.sites else {
        return Ok(Listing {
            configured: false,
            sites: Vec::new(),
        });
    };
    let rows: Vec<SiteRow> =
        sqlx::query_as("SELECT id,slug,revision,live_version_id FROM static_sites ORDER BY slug")
            .fetch_all(&state.pool)
            .await?;
    let sites = rows
        .into_iter()
        .map(|row| row.view(config))
        .collect::<Result<_, _>>()?;
    Ok(Listing {
        configured: true,
        sites,
    })
}

async fn create(
    State(state): State<Shared>,
    AdminWrite(actor): AdminWrite,
    body: Bytes,
) -> Result<Json<Site>, ApiError> {
    let config = configured(&state)?;
    let input: Create = crate::http::read_json(&body)?;
    if !valid_slug(&input.slug) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "SITE_INVALID_SLUG",
            "invalid site slug",
        ));
    }
    let mut connection = durable_connection(&state).await?;
    let mut tx = connection.begin_with("BEGIN IMMEDIATE").await?;
    verify_writer_in(&mut tx, &actor).await?;
    let row = sqlx::query_as::<_, SiteRow>(
        "INSERT INTO static_sites(id,slug,created_at) VALUES (?,?,?) ON CONFLICT(slug) DO NOTHING RETURNING id,slug,revision,live_version_id",
    ).bind(new_id()?).bind(input.slug).bind(Timestamp::now().as_millis()).fetch_optional(&mut *tx).await?
        .ok_or_else(|| ApiError::conflict("SITE_SLUG_TAKEN", "this slug is already in use"))?;
    audit(&mut tx, &actor, "site.created", &row.id).await?;
    let view = row.view(config)?;
    tx.commit().await?;
    Ok(Json(view))
}

async fn history(
    State(state): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
) -> Result<Json<History>, ApiError> {
    let config = configured(&state)?;
    let versions = version_rows(&state, &id)
        .await?
        .into_iter()
        .map(|row| row.view(config))
        .collect::<Result<_, _>>()?;
    Ok(Json(History { versions }))
}

async fn version_rows(state: &Shared, id: &str) -> Result<Vec<VersionRow>, ApiError> {
    check_site(state, id).await?;
    Ok(sqlx::query_as(
        "SELECT id,preview_key,created_at,size,file_count,spa,first_published_at,inspection FROM static_site_versions WHERE site_id=? ORDER BY created_at DESC,id",
    ).bind(id).fetch_all(&state.pool).await?)
}

pub(super) async fn check_site(state: &Shared, id: &str) -> Result<(), ApiError> {
    check_id(id)?;
    let found: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM static_sites WHERE id=?)")
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    if !found {
        return Err(ApiError::not_found());
    }
    Ok(())
}

async fn publish(
    State(state): State<Shared>,
    AdminWrite(actor): AdminWrite,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Site>, ApiError> {
    let input: Publish = crate::http::read_json(&body)?;
    check_id(&input.version_id)?;
    Ok(Json(
        change(
            &state,
            Actor::Browser(&actor),
            &id,
            input.revision,
            Some(&input.version_id),
        )
        .await?,
    ))
}

async fn unpublish(
    State(state): State<Shared>,
    AdminWrite(actor): AdminWrite,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Site>, ApiError> {
    let input: Unpublish = crate::http::read_json(&body)?;
    Ok(Json(
        change(&state, Actor::Browser(&actor), &id, input.revision, None).await?,
    ))
}

async fn change(
    state: &Shared,
    actor: Actor<'_>,
    id: &str,
    revision: u64,
    version: Option<&str>,
) -> Result<Site, ApiError> {
    let config = configured(state)?;
    check_id(id)?;
    let mut connection = durable_connection(state).await?;
    let mut tx = connection.begin_with("BEGIN IMMEDIATE").await?;
    match &actor {
        Actor::Browser(actor) => verify_writer_in(&mut tx, actor).await?,
        Actor::Device(identity) => verify_device(&mut tx, identity).await?,
    }
    let mut row = sqlx::query_as::<_, SiteRow>(
        "SELECT id,slug,revision,live_version_id FROM static_sites WHERE id=?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    if u64::try_from(row.revision).ok() != Some(revision) {
        return Err(crate::planner::version_conflict());
    }
    if row.live_version_id.as_deref() == version {
        return row.view(config);
    }
    let action = if let Some(version) = version {
        let previously: bool = sqlx::query_scalar("SELECT first_published_at IS NOT NULL FROM static_site_versions WHERE site_id=? AND id=?")
            .bind(id).bind(version).fetch_optional(&mut *tx).await?.ok_or_else(ApiError::not_found)?;
        sqlx::query("UPDATE static_site_versions SET first_published_at=coalesce(first_published_at,?) WHERE id=?")
            .bind(Timestamp::now().as_millis()).bind(version).execute(&mut *tx).await?;
        if previously {
            "site.rolled_back"
        } else {
            "site.published"
        }
    } else {
        "site.unpublished"
    };
    row.revision = row
        .revision
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("site revision overflow"))?;
    row.live_version_id = version.map(str::to_owned);
    sqlx::query("UPDATE static_sites SET revision=?,live_version_id=? WHERE id=?")
        .bind(row.revision)
        .bind(version)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let target = version.map_or_else(|| id.to_owned(), |version| format!("{id}/{version}"));
    match actor {
        Actor::Browser(actor) => audit(&mut tx, actor, action, &target).await?,
        Actor::Device(identity) => {
            sqlx::query("INSERT INTO audit_log(account_id,device_id,source_kind,action,target,created_at) VALUES (?,?,'device',?,?,?)")
                .bind(&identity.account_id).bind(&identity.device_id).bind(action).bind(&target)
                .bind(Timestamp::now().as_millis()).execute(&mut *tx).await?;
        }
    }
    let view = row.view(config)?;
    tx.commit().await?;
    Ok(view)
}

async fn remove_version(
    State(state): State<Shared>,
    AdminWrite(actor): AdminWrite,
    Path((id, version)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    configured(&state)?;
    check_id(&id)?;
    check_id(&version)?;
    let _files = state.sites.delivery.write().await;
    let mut connection = durable_connection(&state).await?;
    let mut tx = connection.begin_with("BEGIN IMMEDIATE").await?;
    verify_writer_in(&mut tx, &actor).await?;
    let live: Option<String> =
        sqlx::query_scalar("SELECT live_version_id FROM static_sites WHERE id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    if live.as_deref() == Some(version.as_str()) {
        return Err(ApiError::conflict(
            "SITE_VERSION_LIVE",
            "the live version cannot be removed",
        ));
    }
    let changed = sqlx::query("DELETE FROM static_site_versions WHERE site_id=? AND id=?")
        .bind(&id)
        .bind(&version)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(ApiError::not_found());
    }
    audit(
        &mut tx,
        &actor,
        "site.version_removed",
        &format!("{id}/{version}"),
    )
    .await?;
    tx.commit().await?;
    // 一旦 DB 不再登记此版本，即使清理延迟，原预览也没有访问入口。
    if let Err(error) =
        tokio::fs::remove_dir_all(storage_root(&state).join("versions").join(version)).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("static site version removal deferred until cleanup");
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn audit(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &WebSession,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO audit_log(account_id,source_kind,action,target,created_at) VALUES (?,'web',?,?,?)")
        .bind(&actor.account_id)
        .bind(action)
        .bind(target)
        .bind(Timestamp::now().as_millis())
        .execute(&mut **tx)
        .await?;
    Ok(())
}
