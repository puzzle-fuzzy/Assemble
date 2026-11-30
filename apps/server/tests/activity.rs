//! 临时数据库、真实 HTTP：记录来自业务成功操作，读取只允许已验证管理员。
#![cfg_attr(test, allow(clippy::pedantic))]
mod common;

use assemble_client::{OutgoingFile, TransferOptions};
use assemble_protocol::{
    activity::{ActivitySnapshot, ActivitySourceKind, AdminActivity, AdminActivityTarget},
    admin::{AdminPage, AdminSession},
    primitives::{Platform, Timestamp},
    remote::{RemoteEndReason, RemotePhase, RemoteRequest, RemoteSession},
};
use assemble_server::{activity, admin, audit, auth::Identity};
use common::*;
use reqwest::StatusCode;
use serde_json::{Value, json};

fn get(browser: &Browser, path: &str) -> reqwest::RequestBuilder {
    browser.get(path).header("origin", &browser.origin)
}
async fn value(request: reqwest::RequestBuilder) -> Value {
    let response = request.send().await.unwrap();
    assert!(response.status().is_success(), "{}", response.status());
    response.json().await.unwrap()
}
async fn setup() -> Fixture {
    let f = fixture().await;
    admin::grant_super_admin(&f.server.state.pool, EMAIL)
        .await
        .unwrap();
    log_in(&f.browser).await;
    f
}

#[tokio::test]
async fn sources_keep_authenticated_identity_separate_from_execution_entry_and_legacy_gaps() {
    let mut f = setup().await;
    let device = register(&f, 's', "Codex 的助手", Platform::Macos).await;
    let pool = &f.server.state.pool;
    let owner: String = sqlx::query_scalar("SELECT account_id FROM devices WHERE id=?")
        .bind(&device.device.id)
        .fetch_one(pool)
        .await
        .unwrap();
    for (id, source, device_id) in [
        ("source-web", audit::Source::Web, None),
        (
            "source-device",
            audit::Source::Device,
            Some(device.device.id.as_str()),
        ),
        (
            "source-maintenance",
            audit::Source::Maintenance("audit-maintainer"),
            None,
        ),
        // 清理任务可关联原设备，但执行者仍是系统，不能按非空设备推断入口。
        (
            "source-system",
            audit::Source::System,
            Some(device.device.id.as_str()),
        ),
    ] {
        audit::record(
            pool,
            Some(&owner),
            device_id,
            source,
            "drive.created",
            Some(id),
        )
        .await;
    }
    sqlx::query("INSERT INTO audit_log(account_id,device_id,action,target,created_at) VALUES(?,?,'drive.created','source-legacy',?)")
        .bind(&owner).bind(&device.device.id).bind(Timestamp::now().as_millis())
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO audit_log(account_id,action,target,created_at) VALUES(?,'send.expired','source-legacy-expiry',?)")
        .bind(&owner).bind(Timestamp::now().as_millis()).execute(pool).await.unwrap();
    let records = listing(&f, "q=source-&pageSize=100").await;
    assert_eq!(records.total, 6);
    let event = |id: &str| {
        records
            .items
            .iter()
            .find(|row| row.subject.as_ref().is_some_and(|s| s.id == id))
            .unwrap()
    };
    assert_eq!(event("source-web").source.kind, ActivitySourceKind::Web);
    assert!(event("source-web").actor.device_id.is_none());
    assert_eq!(
        event("source-device").source.kind,
        ActivitySourceKind::Device
    );
    assert_eq!(
        event("source-device").actor.device_name.as_deref(),
        Some("Codex 的助手")
    );
    assert!(event("source-device").source.name.is_none());
    assert_eq!(
        event("source-maintenance").source.kind,
        ActivitySourceKind::Maintenance
    );
    assert_eq!(
        event("source-maintenance").source.name.as_deref(),
        Some("audit-maintainer")
    );
    assert_eq!(
        event("source-maintenance").actor.account_id.as_deref(),
        Some(owner.as_str())
    );
    assert_eq!(
        event("source-system").source.kind,
        ActivitySourceKind::System
    );
    assert!(event("source-system").actor.account_id.is_none());
    assert_eq!(
        event("source-system").actor.device_id.as_deref(),
        Some(device.device.id.as_str())
    );
    assert_eq!(
        event("source-legacy").source.kind,
        ActivitySourceKind::Unknown
    );
    assert_eq!(
        event("source-legacy").actor.device_name.as_deref(),
        Some("Codex 的助手")
    );
    assert_eq!(
        event("source-legacy-expiry").source.kind,
        ActivitySourceKind::Unknown
    );
    assert!(event("source-legacy-expiry").actor.account_id.is_none());
    assert_eq!(listing(&f, "q=audit-maintainer").await.total, 1);
    assert_eq!(
        target(&f, "file", "source-maintenance").await.events[0].source,
        event("source-maintenance").source
    );
    f.server.stop().await;
}

#[tokio::test]
async fn source_migration_preserves_old_audit_rows_and_the_applied_migration_ledger() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let preceding = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            sqlx::migrate!("./migrations")
                .migrations
                .iter()
                .filter(|m| m.version < 23)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    preceding.run(&pool).await.unwrap();
    for device in [None, Some("old-device")] {
        sqlx::query("INSERT INTO audit_log(account_id,device_id,action,target,created_at) VALUES('old-account',?,'media.updated','shared:shared:movie',123)")
            .bind(device).execute(&pool).await.unwrap();
    }
    let old_rows = "SELECT id,account_id,device_id,action,target,created_at,actor_name,actor_device_name,category,subject_kind,subject_id,subject_name,subject_owner,snapshot,event_key FROM audit_log ORDER BY id";
    // 将所有既有列逐项保存，不仅检查条目数或新列的默认值。
    async fn cells(pool: &sqlx::SqlitePool, query: &str) -> Vec<Vec<Option<String>>> {
        use sqlx::Row;
        sqlx::query(sqlx::AssertSqlSafe(query))
            .fetch_all(pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| {
                (0..row.len())
                    .map(|i| {
                        row.try_get::<Option<String>, _>(i)
                            .unwrap_or_else(|_| Some(row.get::<i64, _>(i).to_string()))
                    })
                    .collect()
            })
            .collect()
    }
    let before = cells(&pool, old_rows).await;
    let ledger = "SELECT version,description,success,checksum FROM _sqlx_migrations WHERE version<23 ORDER BY version";
    let ledger_before: Vec<(i64, String, bool, Vec<u8>)> =
        sqlx::query_as(ledger).fetch_all(&pool).await.unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    assert_eq!(cells(&pool, old_rows).await, before);
    let ledger_after: Vec<(i64, String, bool, Vec<u8>)> =
        sqlx::query_as(ledger).fetch_all(&pool).await.unwrap();
    assert_eq!(ledger_after, ledger_before);
    let sources: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT source_kind,source_name FROM audit_log")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(sources, vec![("unknown".into(), None); 2]);
    for (kind, name) in [
        ("forged", None),
        ("web", Some("audit-maintainer")),
        ("device", Some("audit-maintainer")),
    ] {
        assert!(sqlx::query("INSERT INTO audit_log(action,created_at,source_kind,source_name) VALUES('probe',123,?,?)")
            .bind(kind).bind(name).execute(&pool).await.is_err());
    }
    pool.close().await;
}
async fn listing(f: &Fixture, query: &str) -> AdminPage<AdminActivity> {
    let response = get(&f.browser, &format!("/v1/admin/activity?{query}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.headers()["cross-origin-resource-policy"],
        "same-origin"
    );
    response.json().await.unwrap()
}
async fn target(f: &Fixture, kind: &str, id: &str) -> AdminActivityTarget {
    serde_json::from_value(
        value(get(
            &f.browser,
            &format!("/v1/admin/activity/targets/{kind}/{id}"),
        ))
        .await,
    )
    .unwrap()
}

#[tokio::test]
async fn permissions_apply_to_listing_history_and_exact_file_metadata() {
    let mut f = fixture().await;
    let device = register(&f, 'a', "Windows", Platform::Windows).await;
    let paths = [
        "/v1/admin/activity",
        "/v1/admin/activity/targets/file/unknown",
        "/v1/admin/drive/files/unknown",
    ];
    let anonymous = Browser::new(&f.browser.origin);
    for path in paths {
        assert_eq!(get(&anonymous, path).send().await.unwrap().status(), 401);
        assert_eq!(get(&f.browser, path).send().await.unwrap().status(), 403);
        assert_eq!(
            get(&anonymous, path)
                .bearer_auth(device.token.expose())
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    admin::grant_super_admin(&f.server.state.pool, EMAIL)
        .await
        .unwrap();
    for path in paths {
        assert_eq!(
            f.browser
                .get(path)
                .header("origin", "https://foreign.test")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    sqlx::query("UPDATE accounts SET email_verified_at=NULL")
        .execute(&f.server.state.pool)
        .await
        .unwrap();
    assert_eq!(
        get(&f.browser, paths[0]).send().await.unwrap().status(),
        403
    );
    f.server.stop().await;
}

#[tokio::test]
async fn real_upload_rename_delete_and_transfer_keep_actor_and_historical_object_names() {
    let mut f = setup().await;
    let pc = register(&f, 'a', "工作电脑", Platform::Windows).await;
    let mac = register(&f, 'b', "MacBook", Platform::Macos).await;
    let directory = f.dir.path().join("local-secret-directory");
    tokio::fs::create_dir(&directory).await.unwrap();
    let path = directory.join("周报.txt");
    tokio::fs::write(&path, b"private-file-content")
        .await
        .unwrap();
    let file = OutgoingFile::open(&path, &pc.cancel).await.unwrap();
    let kept = pc
        .drive_upload("合同.txt", &file, TransferOptions::new(&pc.cancel), None)
        .await
        .unwrap();
    let exact = value(get(
        &f.browser,
        &format!("/v1/admin/drive/files/{}", kept.id),
    ))
    .await;
    assert_eq!(exact["id"], kept.id);
    assert_eq!(exact["name"], "合同.txt");
    pc.drive_rename(
        &kept.id,
        &assemble_protocol::drive::RenameInput {
            name: "新合同.txt".into(),
        },
        &pc.options(),
    )
    .await
    .unwrap();
    let mut events = mac.open_events();
    wait_devices(&mut events, |devices| {
        online_of(devices, "MacBook").is_some_and(|d| d.online)
    })
    .await;
    let sent = pc
        .send_to_device(
            &mac.device.id,
            &file,
            TransferOptions::new(&pc.cancel),
            None,
        )
        .await
        .unwrap();
    mac.send_accept(&sent.id, &mac.options()).await.unwrap();
    pc.drive_delete(&kept.id, &pc.options()).await.unwrap();
    let logs = listing(&f, "category=files").await;
    let upload = logs
        .items
        .iter()
        .find(|row| row.action == "drive.created")
        .unwrap();
    assert_eq!(upload.actor.device_name.as_deref(), Some("工作电脑"));
    assert_eq!(upload.actor.name.as_deref(), Some("Alex Wang"));
    assert_eq!(upload.source.kind, ActivitySourceKind::Device);
    assert!(upload.source.name.is_none());
    assert_eq!(
        upload.subject.as_ref().unwrap().name.as_deref(),
        Some("合同.txt")
    );
    assert!(!upload.subject.as_ref().unwrap().available);
    assert!(matches!(&upload.snapshot,Some(ActivitySnapshot::File{name,..}) if name=="合同.txt"));
    let deleted = target(&f, "file", &kept.id).await;
    assert!(!deleted.subject.available);
    assert_eq!(deleted.events.len(), 3);
    assert!(matches!(deleted.snapshot,Some(ActivitySnapshot::File{name,..}) if name=="新合同.txt"));
    assert_eq!(
        get(&f.browser, &format!("/v1/admin/drive/files/{}", kept.id))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let transfer = target(&f, "transfer", &sent.id).await;
    assert_eq!(transfer.events.len(), 2);
    assert_eq!(transfer.events[0].action, "send.accepted");
    assert_eq!(
        transfer.events[0].actor.device_id.as_deref(),
        Some(mac.device.id.as_str())
    );
    assert!(
        matches!(transfer.snapshot,Some(ActivitySnapshot::Transfer{state,from_device_name,to_device_name,..}) if state=="delivered"&&from_device_name=="工作电脑"&&to_device_name=="MacBook")
    );
    let serialized = serde_json::to_string(&listing(&f, "").await).unwrap();
    for secret in [
        "private-file-content",
        "local-secret-directory",
        pc.token.expose(),
        mac.token.expose(),
    ] {
        assert!(!serialized.contains(secret));
    }
    f.server.stop().await;
}

fn content(title: &str) -> Value {
    json!({"published":false,"mediaType":"movie","title":title,"originalTitle":"","year":2026,"releaseDate":null,"overview":"private-overview","genres":[],"episodeCount":null,"status":"planned","watchedAt":null,"review":"private-review","notes":"private-notes","magnetUri":null})
}
#[tokio::test]
async fn media_and_collection_edits_are_audited_including_deletion_without_private_content() {
    let mut f = setup().await;
    let session: AdminSession =
        serde_json::from_value(value(get(&f.browser, "/v1/admin/session")).await).unwrap();
    let write = |method, path: &str| {
        f.browser
            .http
            .request(method, format!("{}{path}", f.browser.origin))
            .header("origin", &f.browser.origin)
            .header("x-csrf-token", &session.csrf_token)
            .header("x-assemble-source", "maintenance")
            .header("x-assemble-executor", "Codex")
    };
    let created = value(
        write(reqwest::Method::POST, "/v1/admin/media/entries")
            .json(&json!({"content":content("原片名"),"requestId":"activity-film"})),
    )
    .await;
    let id = created["item"]["id"].as_str().unwrap();
    let entry = format!("/v1/admin/media/entries/{id}");
    value(
        write(reqwest::Method::PUT, &entry).json(&json!({"version":1,"content":content("新片名")})),
    )
    .await;
    assert_eq!(
        write(reqwest::Method::PUT, &entry)
            .json(&json!({"version":1,"content":content("不应写入")}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let collection=value(write(reqwest::Method::POST,"/v1/admin/media/collections").json(&json!({"title":"专题","description":"private-description","entryIds":[id],"requestId":"activity-collection"}))).await;
    let cid = collection["item"]["id"].as_str().unwrap();
    let cpath = format!("/v1/admin/media/collections/{cid}");
    let updated = value(write(reqwest::Method::PUT, &cpath).json(
        &json!({"version":1,"title":"新专题","description":"private-description","entryIds":[id]}),
    ))
    .await;
    assert_eq!(updated["item"]["version"], 2);
    assert!(
        write(reqwest::Method::DELETE, &cpath)
            .json(&json!({"version":2}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        write(reqwest::Method::DELETE, &entry)
            .json(&json!({"version":2}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let page = listing(&f, "category=media").await;
    assert_eq!(page.total, 6);
    assert!(
        page.items
            .iter()
            .all(|row| row.source.kind == ActivitySourceKind::Web && row.source.name.is_none())
    );
    assert!(
        page.items
            .iter()
            .all(|row| row.actor.device_id.is_none() && row.actor.account_id.is_some())
    );
    let movie = target(&f, "media", id).await;
    assert_eq!(movie.events.len(), 3);
    assert_eq!(
        movie.events[2].subject.as_ref().unwrap().name.as_deref(),
        Some("原片名")
    );
    let collection = target(&f, "collection", cid).await;
    assert_eq!(collection.events.len(), 3);
    assert!(!collection.subject.available);
    let serialized = serde_json::to_string(&page).unwrap();
    for secret in [
        "private-overview",
        "private-review",
        "private-notes",
        "private-description",
        session.csrf_token.as_str(),
    ] {
        assert!(!serialized.contains(secret));
    }
    f.server.stop().await;
}

#[tokio::test]
async fn remote_consent_and_repeated_approval_and_end_create_one_record_per_transition() {
    let mut f = setup().await;
    let controller = register(&f, 'a', "Windows", Platform::Windows).await;
    let host = register(&f, 'b', "Mac", Platform::Macos).await;
    let mut stream = host.open_events();
    next_event(&mut stream).await;
    let session = controller
        .remote_request(
            &RemoteRequest {
                host_id: host.device.id.clone(),
            },
            &controller.options(),
        )
        .await
        .unwrap();
    assert_eq!(
        f.browser
            .http
            .post(format!(
                "{}/v1/remote/sessions/{}/accept",
                f.browser.origin, session.id
            ))
            .bearer_auth(host.token.expose())
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    prepare_remote(&controller, &host, &session).await;
    for _ in 0..2 {
        host.remote_accept(&session.id, &host.options())
            .await
            .unwrap();
    }
    for _ in 0..2 {
        controller
            .remote_end(&session.id, &controller.options())
            .await
            .unwrap();
    }
    f.server.state.remote.prune(&f.server.state.pool).await;
    let detail = target(&f, "remote", &session.id).await;
    assert_eq!(detail.events.len(), 3);
    assert_eq!(detail.events[0].action, "remote.ended");
    assert_eq!(detail.events[1].actor.device_name.as_deref(), Some("Mac"));
    assert_eq!(
        detail.events[2].actor.device_name.as_deref(),
        Some("Windows")
    );
    assert!(
        matches!(&detail.events[2].snapshot,Some(ActivitySnapshot::Remote{phase,..}) if phase=="pending")
    );
    assert!(
        matches!(&detail.events[1].snapshot,Some(ActivitySnapshot::Remote{phase,..}) if phase=="active")
    );
    let raw = serde_json::to_string(&detail).unwrap();
    for field in ["verification", "handshake", "nonce", "chunks", "clipboard"] {
        assert!(!raw.contains(field));
    }
    f.server.stop().await;
}

#[tokio::test]
async fn administrators_see_other_accounts_private_edits_without_leaking_sessions_or_notes() {
    let mut f = setup().await;
    let owner = assemble_server::accounts::create(
        &f.server.state.pool,
        "bob",
        "另一位用户",
        assemble_server::SecretString::new(PASSWORD.to_owned()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE accounts SET email='bob@example.test',email_verified_at=1 WHERE id=?")
        .bind(&owner.id)
        .execute(&f.server.state.pool)
        .await
        .unwrap();
    let browser = Browser::new(&f.browser.origin);
    assert!(
        try_login(&browser, "bob", PASSWORD, "")
            .await
            .status
            .is_success()
    );
    let csrf: String = sqlx::query_scalar("SELECT csrf_token FROM web_sessions WHERE account_id=?")
        .bind(&owner.id)
        .fetch_one(&f.server.state.pool)
        .await
        .unwrap();
    let body = json!({"content":content("本人私人影片"),"requestId":"private-activity"});
    let created = value(
        browser
            .http
            .post(format!("{}/v1/media/private/entries", browser.origin))
            .header("origin", &browser.origin)
            .header("x-csrf-token", &csrf)
            .json(&body),
    )
    .await;
    let id = created["item"]["id"].as_str().unwrap();
    let records = listing(&f, "category=media").await;
    assert_eq!(records.total, 1);
    assert_eq!(records.items[0].actor.name.as_deref(), Some("另一位用户"));
    assert_eq!(
        records.items[0]
            .subject
            .as_ref()
            .unwrap()
            .owner_id
            .as_deref(),
        None
    );
    assert_eq!(records.items[0].subject.as_ref().unwrap().id, id);
    assert!(records.items[0].actor.device_id.is_none());
    assert!(!serde_json::to_string(&records).unwrap().contains(&csrf));
    assert!(
        !serde_json::to_string(&records)
            .unwrap()
            .contains("private-notes")
    );
    assert_eq!(
        get(&browser, "/v1/admin/activity")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    f.server.stop().await;
}

#[tokio::test]
async fn delayed_remote_writes_do_not_reopen_ended_sessions_and_restart_ends_unfinished_ones_once()
{
    let mut f = setup().await;
    let pc = register(&f, 'a', "Windows", Platform::Windows).await;
    let owner = sqlx::query_scalar::<_, String>("SELECT id FROM accounts WHERE username='alex'")
        .fetch_one(&f.server.state.pool)
        .await
        .unwrap();
    let actor = Identity {
        account_id: owner.clone(),
        device_id: pc.device.id.clone(),
        device_name: "Windows".into(),
    };
    let at = |offset: i64| Timestamp::from_millis(1_800_000_000_000 + offset).unwrap();
    let mut session = RemoteSession {
        id: "delayed".into(),
        controller_id: pc.device.id.clone(),
        controller_name: "Windows".into(),
        host_id: "host".into(),
        host_name: "Mac".into(),
        phase: RemotePhase::Ended,
        created_at: at(0),
        end_reason: Some(RemoteEndReason::Stopped),
        verification: Some("NEVER-LOG-SAS".into()),
    };
    assert!(
        activity::record_remote(
            &f.server.state.pool,
            &owner,
            Some(&actor),
            audit::Source::Device,
            "remote.ended",
            &session,
            at(20)
        )
        .await
    );
    session.phase = RemotePhase::Active;
    session.end_reason = None;
    assert!(
        activity::record_remote(
            &f.server.state.pool,
            &owner,
            Some(&actor),
            audit::Source::Device,
            "remote.accepted",
            &session,
            at(10)
        )
        .await
    );
    session.phase = RemotePhase::Pending;
    assert!(
        activity::record_remote(
            &f.server.state.pool,
            &owner,
            Some(&actor),
            audit::Source::Device,
            "remote.requested",
            &session,
            at(0)
        )
        .await
    );
    let detail = target(&f, "remote", "delayed").await;
    assert!(matches!(detail.snapshot,Some(ActivitySnapshot::Remote{phase,..}) if phase=="ended"));
    assert_eq!(detail.updated_at, at(20));
    assert_eq!(
        detail
            .events
            .iter()
            .map(|event| event.occurred_at)
            .collect::<Vec<_>>(),
        vec![at(20), at(10), at(0)]
    );
    session.id = "restart".into();
    activity::record_remote(
        &f.server.state.pool,
        &owner,
        Some(&actor),
        audit::Source::Device,
        "remote.requested",
        &session,
        at(0),
    )
    .await;
    activity::recover_remote(&f.server.state.pool)
        .await
        .unwrap();
    activity::recover_remote(&f.server.state.pool)
        .await
        .unwrap();
    let recovered = target(&f, "remote", "restart").await;
    assert_eq!(recovered.events.len(), 2);
    assert!(
        recovered
            .events
            .iter()
            .find(|event| event.action == "remote.ended")
            .unwrap()
            .actor
            .account_id
            .is_none()
    );
    assert!(
        matches!(&recovered.snapshot,Some(ActivitySnapshot::Remote{phase,end_reason,..}) if phase=="ended"&&end_reason.as_deref()==Some("expired"))
    );
    assert!(
        !serde_json::to_string(&recovered)
            .unwrap()
            .contains("NEVER-LOG-SAS")
    );
    f.server.stop().await;
}

#[tokio::test]
async fn filters_use_literal_search_stable_pagination_and_beijing_calendar_day_boundaries() {
    let mut f = setup().await;
    let pool = &f.server.state.pool;
    for (id, at) in [
        ("before", 1_801_065_599_999_i64),
        ("first", 1_801_065_600_000),
        ("second", 1_801_065_600_000),
        ("after", 1_801_152_000_000),
    ] {
        sqlx::query("INSERT INTO audit_log(action,target,created_at) VALUES('drive.created',?,?)")
            .bind(id)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
    }
    // 时间由给定 UTC 时间换算为北京时间，再按同一天筛选，避免测试依赖运行机时区。
    let day = chrono::DateTime::from_timestamp_millis(1_801_065_600_000)
        .unwrap()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .date_naive()
        .to_string();
    let date = format!("from={day}&through={day}&pageSize=1");
    let one = listing(&f, &date).await;
    assert_eq!(one.total, 2);
    assert_eq!(one.items[0].subject.as_ref().unwrap().id, "second");
    let two = listing(&f, &format!("{date}&page=2")).await;
    assert_eq!(two.items[0].subject.as_ref().unwrap().id, "first");
    assert_eq!(listing(&f, "q=%25").await.total, 0);
    assert_eq!(listing(&f, "q=FiRsT").await.total, 1);
    assert_eq!(listing(&f, "category=remote").await.total, 0);
    let missing = target(&f, "file", "first").await;
    assert!(missing.snapshot.is_none());
    assert!(!missing.subject.available);
    assert_eq!(missing.events.len(), 1);
    for query in [
        "category=secrets",
        "page=0",
        "pageSize=101",
        "from=2026-02-30",
        "from=2026-11-29&through=2026-11-27",
        "q=%00",
    ] {
        assert_eq!(
            get(&f.browser, &format!("/v1/admin/activity?{query}"))
                .send()
                .await
                .unwrap()
                .status(),
            400,
            "{query}"
        );
    }
    f.server.stop().await;
}

#[tokio::test]
async fn upgrading_old_audit_rows_does_not_invent_historical_snapshots_or_delete_records() {
    use sqlx::{migrate::Migrator, sqlite::SqlitePoolOptions};
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let before = Migrator {
        migrations: std::borrow::Cow::Owned(
            sqlx::migrate!("./migrations")
                .migrations
                .iter()
                .filter(|m| m.version < 15)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    before.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO audit_log(account_id,device_id,action,target,created_at) VALUES('old-account','old-device','media.updated','private:old-account:entry-1',123)")
        .execute(&pool).await.unwrap();
    let before_count: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let row: (String, String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT category,subject_id,snapshot,actor_name FROM audit_log")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, ("media".into(), "entry-1".into(), None, None));
    let source: (String, Option<String>) =
        sqlx::query_as("SELECT source_kind,source_name FROM audit_log")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(source, ("unknown".into(), None));
    assert_eq!(
        before_count,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audit_log")
            .fetch_one(&pool)
            .await
            .unwrap()
    );
}
