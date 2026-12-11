//! 数据库：数据目录里的一个 SQLite 文件。启动时建表，之后按迁移脚本升级。

use std::path::Path;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

/// 数据目录里数据库文件的名字。
pub const DATABASE_FILE: &str = "assemble.sqlite3";

/// 另一个进程写库时，最多等它这么久。
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("the data directory could not be prepared: {0}")]
    Directory(#[from] std::io::Error),
    #[error("the database could not be opened: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the database schema could not be migrated: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
}

/// 打开（必要时创建）数据库，并把迁移跑到最新。
///
/// 数据目录里存着密码散列与令牌摘要，所以新建的目录只有本人可读。
pub async fn open(data_dir: &Path) -> Result<SqlitePool, DbError> {
    let created = !data_dir.exists();
    tokio::fs::create_dir_all(data_dir).await?;
    if created {
        restrict_to_owner(data_dir)?;
    }
    let options = SqliteConnectOptions::new()
        .filename(data_dir.join(DATABASE_FILE))
        .create_if_missing(true)
        // WAL：读写互不阻塞，单个进程里够用；断电时最多丢最后几个事务。
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

/// 把目录权限收成"仅本人"。
///
/// 只在启动时做一次，用的是同步接口。读与写这两步在哪个平台上都可能失败，所以返回值
/// 在哪个平台上都有意义：把它们整个藏进 `#[cfg(unix)]` 里的话，Windows 上它就成了
/// 一个永远不失败的 `Result`，静态检查会报"不必要的返回值"（写成异步的话，又会报
/// "没有 await 的异步函数"）。按平台不同的只有"什么叫仅本人"。
fn restrict_to_owner(data_dir: &Path) -> Result<(), std::io::Error> {
    let mut permissions = std::fs::metadata(data_dir)?.permissions();
    keep_to_owner(&mut permissions);
    std::fs::set_permissions(data_dir, permissions)
}

/// 类 Unix 上只留本人的读、写、进入。
#[cfg(unix)]
fn keep_to_owner(permissions: &mut std::fs::Permissions) {
    use std::os::unix::fs::PermissionsExt;

    permissions.set_mode(0o700);
}

/// Windows 上没有对应的权限位可设：原样写回去，什么都不改。
#[cfg(not(unix))]
fn keep_to_owner(_permissions: &mut std::fs::Permissions) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_versions_are_unique_and_preserve_the_two_integrated_scripts() {
        let migrations = sqlx::migrate!("./migrations");
        let versions: Vec<i64> = migrations
            .iter()
            .map(|migration| migration.version)
            .collect();
        assert!(versions.windows(2).all(|pair| pair[0] < pair[1]));
        for (version, checksum) in [
            (
                21,
                "b12740cd017ae66232618c404321840daa6e606cc5c086d0d1d627058dd2de13fb0296987230e8396030f33285d88476",
            ),
            (
                22,
                "7f1426a4afa5b8dec8b31cd8e79505686f1df5b3b0e521748d631e283e144a76cb6b97e9f1b4e4cd21813c2dc0be14e2",
            ),
        ] {
            // 只分配整合后的编号：已提交 SQL 的字节与校验和不随合并改变。
            let migration = migrations
                .iter()
                .find(|migration| migration.version == version)
                .unwrap();
            assert_eq!(
                assemble_protocol::primitives::to_hex(&migration.checksum),
                checksum
            );
        }
    }

    async fn planner_rows(pool: &SqlitePool) -> Vec<Vec<String>> {
        let mut tables = Vec::new();
        for query in [
            "SELECT json_array(id,username,display_name,password_hash,created_at,email,email_verified_at,password_enabled,avatar_url,is_super_admin,last_login_at,suspended_at,planner_revision) FROM accounts ORDER BY id",
            "SELECT json_array(id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,remind_before,notes,status,version,created_by,created_at,updated_at) FROM schedules ORDER BY id",
            "SELECT json_array(id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) FROM reminders ORDER BY id",
        ] {
            tables.push(sqlx::query_scalar(query).fetch_all(pool).await.unwrap());
        }
        tables
    }

    async fn migration_rows(pool: &SqlitePool, through: i64) -> Vec<String> {
        sqlx::query_scalar("SELECT json_array(version,description,installed_on,success,hex(checksum),execution_time) FROM _sqlx_migrations WHERE version<=? ORDER BY version")
            .bind(through).fetch_all(pool).await.unwrap()
    }

    async fn site_rows(pool: &SqlitePool) -> (Vec<String>, Vec<String>) {
        let sites = sqlx::query_scalar("SELECT json_array(id,slug,revision,live_version_id,created_at) FROM static_sites ORDER BY id")
            .fetch_all(pool).await.unwrap();
        let versions = sqlx::query_scalar("SELECT json_array(id,site_id,preview_key,created_at,size,file_count,spa,inspection,first_published_at) FROM static_site_versions ORDER BY id")
            .fetch_all(pool).await.unwrap();
        (sites, versions)
    }

    #[tokio::test]
    async fn static_sites_upgrade_preserves_applied_agenda_data_revision_and_migration_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let old = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.path().join(DATABASE_FILE))
                    .create_if_missing(true)
                    .foreign_keys(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await
            .unwrap();
        let preceding = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                sqlx::migrate!("./migrations")
                    .migrations
                    .iter()
                    .filter(|migration| migration.version <= 21)
                    .cloned()
                    .collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        preceding.run(&old).await.unwrap();
        let now = 1_795_000_000_000_i64;
        sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at,email,email_verified_at,last_login_at) VALUES('owner','owner','原账户','fixture-hash',?,'owner@example.test',?,?)")
            .bind(now - 10_000).bind(now - 9_000).bind(now - 8_000).execute(&old).await.unwrap();
        sqlx::query("INSERT INTO schedules(id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,remind_before,notes,status,version,created_by,created_at,updated_at) VALUES('old-schedule','owner','原日程','旧地点','测试路1号',?,?,'weekly',?,15,'原备注','upcoming',7,'旧设备',?,?)")
            .bind(now).bind(now + 3_600_000).bind(now + 7 * 86_400_000).bind(now - 5_000).bind(now - 1_000).execute(&old).await.unwrap();
        sqlx::query("INSERT INTO reminders(id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) VALUES('old-reminder','owner','原提醒',?,'提醒备注','fired',9,'旧设备',?,?)")
            .bind(now - 1_000).bind(now - 5_000).bind(now - 500).execute(&old).await.unwrap();
        sqlx::query("UPDATE schedules SET notes='已修改的备注',version=8,updated_at=? WHERE id='old-schedule'")
            .bind(now).execute(&old).await.unwrap();
        let revision_before: i64 =
            sqlx::query_scalar("SELECT planner_revision FROM accounts WHERE id='owner'")
                .fetch_one(&old)
                .await
                .unwrap();
        assert_eq!(revision_before, 3, "先证明这是已应用日程触发器的旧库");
        let before = planner_rows(&old).await;
        let ledger_before = migration_rows(&old, 21).await;
        assert_eq!(ledger_before.len(), 21);
        let absent: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('static_sites','static_site_versions')")
            .fetch_one(&old).await.unwrap();
        assert_eq!(absent, 0);
        old.close().await;

        // 正常启动只追加 22，不改写旧 SQL、已安装时间或旧迁移的执行回执。
        let upgraded = open(dir.path()).await.unwrap();
        assert_eq!(planner_rows(&upgraded).await, before);
        assert_eq!(migration_rows(&upgraded, 21).await, ledger_before);
        let ledger_after = migration_rows(&upgraded, 22).await;
        assert_eq!(ledger_after.len(), ledger_before.len() + 1);
        let added: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM _sqlx_migrations WHERE version=22 AND success=1",
        )
        .fetch_one(&upgraded)
        .await
        .unwrap();
        assert_eq!(added, 1);
        sqlx::query("INSERT INTO static_sites(id,slug,created_at) VALUES('site','upgrade-site',?)")
            .bind(now)
            .execute(&upgraded)
            .await
            .unwrap();
        sqlx::query("INSERT INTO static_site_versions(id,site_id,preview_key,created_at,size,file_count,spa) VALUES('version','site','isolated-upgrade-preview',?,12,1,0)")
            .bind(now).execute(&upgraded).await.unwrap();
        sqlx::query(
            "UPDATE static_sites SET live_version_id='version',revision=revision+1 WHERE id='site'",
        )
        .execute(&upgraded)
        .await
        .unwrap();
        let live: (i64, String, String) = sqlx::query_as("SELECT s.revision,s.live_version_id,v.inspection FROM static_sites s JOIN static_site_versions v ON v.site_id=s.id AND v.id=s.live_version_id WHERE s.id='site'")
            .fetch_one(&upgraded).await.unwrap();
        assert_eq!(live, (2, "version".into(), "{}".into()));
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(&upgraded)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(planner_rows(&upgraded).await, before);
        let sites_after = site_rows(&upgraded).await;
        upgraded.close().await;

        let reopened = open(dir.path()).await.unwrap();
        assert_eq!(planner_rows(&reopened).await, before);
        assert_eq!(site_rows(&reopened).await, sites_after);
        assert_eq!(migration_rows(&reopened, 22).await, ledger_after);
        reopened.close().await;
    }

    #[tokio::test]
    async fn opening_creates_the_file_and_runs_every_migration_once() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open(dir.path()).await.unwrap();

        let mut tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        tables.sort_unstable();
        assert_eq!(
            tables,
            vec![
                "_sqlx_migrations",
                "accounts",
                "activity_subjects",
                "audit_log",
                "blob_cleanup",
                "blobs",
                "desktop_auth_codes",
                "device_pairings",
                "devices",
                "dht_control",
                "dht_observations",
                "drive_files",
                "drive_folder_requests",
                "drive_folders",
                "drive_trash",
                "drive_upload_parts",
                "drive_uploads",
                "email_actions",
                "email_rate_limits",
                "github_identities",
                "hosted_magnets",
                "life_captures",
                "life_proposals",
                "life_requests",
                "life_review_claims",
                "life_review_inputs",
                "life_reviews",
                "life_state",
                "life_tasks",
                "login_events",
                "media_asset_variants",
                "media_assets",
                "media_catalog_assets",
                "media_collection_entries",
                "media_collections",
                "media_entries",
                "media_entry_assets",
                "media_identities",
                "media_import_asset_refs",
                "media_import_catalog",
                "media_import_catalog_assets",
                "media_import_files",
                "media_import_runs",
                "media_jobs",
                "media_mutations",
                "memo_requests",
                "memos",
                "notifications",
                "planner_contacts",
                "planner_import_baselines",
                "planner_import_runs",
                "planner_mutations",
                "record_locations",
                "reminders",
                "schedule_participants",
                "schedules",
                "sends",
                "shared_text",
                "static_site_versions",
                "static_sites",
                "system_notification_reads",
                "system_notification_state",
                "upload_cleanup",
                "upload_reservations",
                "web_sessions"
            ]
        );
        assert!(dir.path().join(DATABASE_FILE).exists());

        // 再开一次：迁移不会重复执行，也不会报错。
        drop(pool);
        let again = open(dir.path()).await.unwrap();
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(&again)
            .await
            .unwrap();
        assert_eq!(
            applied,
            sqlx::migrate!("./migrations").migrations.len() as i64
        );
    }

    #[tokio::test]
    async fn an_existing_database_is_upgraded_in_place_without_touching_its_rows() {
        // 正式服务器上的库不是空着开始迁移的：先按第一版结构建库、放进数据，再升级。
        let dir = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join(DATABASE_FILE))
            .create_if_missing(true);
        let old = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        // 只跑第一个迁移：这才是"升级之前"的那个库，迁移账本里记着第一版已经应用。
        let first_version = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                sqlx::migrate!("./migrations")
                    .migrations
                    .iter()
                    .take(1)
                    .cloned()
                    .collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        first_version.run(&old).await.unwrap();
        let now = 1_795_000_000_000_i64;
        sqlx::query(
            "INSERT INTO accounts (id, username, display_name, password_hash, created_at)              VALUES ('a1', 'alex', 'Alex', 'hash', ?)",
        )
        .bind(now)
        .execute(&old)
        .await
        .unwrap();
        old.close().await;

        let upgraded = open(dir.path()).await.unwrap();
        let account: Option<String> =
            sqlx::query_scalar("SELECT username FROM accounts WHERE id = 'a1'")
                .fetch_optional(&upgraded)
                .await
                .unwrap();
        assert_eq!(account.as_deref(), Some("alex"));
        let admin_defaults: (bool, Option<i64>) =
            sqlx::query_as("SELECT is_super_admin, last_login_at FROM accounts WHERE id = 'a1'")
                .fetch_one(&upgraded)
                .await
                .unwrap();
        assert_eq!(admin_defaults, (false, None));
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table'              AND name IN ('schedules', 'reminders', 'notifications', 'planner_mutations')",
        )
        .fetch_one(&upgraded)
        .await
        .unwrap();
        assert_eq!(tables, 4);
    }

    #[tokio::test]
    async fn a_directory_that_cannot_be_created_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, b"x").unwrap();
        let error = open(&blocked.join("nested")).await.unwrap_err();
        assert!(matches!(error, DbError::Directory(_)), "{error}");
    }

    #[tokio::test]
    async fn trash_upgrade_preserves_populated_n2_hierarchy_versions_and_audits() {
        let dir = tempfile::tempdir().unwrap();
        let old = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.path().join(DATABASE_FILE))
                    .create_if_missing(true)
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        let preceding = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                sqlx::migrate!("./migrations")
                    .migrations
                    .iter()
                    .filter(|migration| migration.version < 16)
                    .cloned()
                    .collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        preceding.run(&old).await.unwrap();
        sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at) VALUES('owner','owner','Owner','unused-test-hash',123)").execute(&old).await.unwrap();
        for (id, parent) in [("parent", None), ("child", Some("parent"))] {
            sqlx::query("INSERT INTO drive_folders(id,account_id,parent_id,name,version,created_at,updated_at) VALUES(?,'owner',?,?,4,123,456)")
                .bind(id).bind(parent).bind(id).execute(&old).await.unwrap();
        }
        let digest = "a".repeat(64);
        sqlx::query("INSERT INTO blobs(sha256,size,refcount,created_at) VALUES(?,0,1,123)")
            .bind(&digest)
            .execute(&old)
            .await
            .unwrap();
        sqlx::query("INSERT INTO drive_files(id,account_id,parent_id,name,size,sha256,version,created_at,updated_at) VALUES('file','owner','child','旧<文件>',0,?,7,123,456)").bind(&digest).execute(&old).await.unwrap();
        // 历史夹具使用当时的写入形状，不能让新版审计入口假装支持旧结构。
        sqlx::query("INSERT INTO audit_log(account_id,action,target,created_at) VALUES('owner','drive.created','file',123)")
            .execute(&old).await.unwrap();
        let audit_before: String =
            sqlx::query_scalar("SELECT snapshot FROM audit_log WHERE action='drive.created'")
                .fetch_one(&old)
                .await
                .unwrap();
        old.close().await;
        let new = open(dir.path()).await.unwrap();
        let folders:Vec<(String,Option<String>,i64,i64,i64)> = sqlx::query_as("SELECT id,parent_id,version,created_at,updated_at FROM active_drive_folders ORDER BY id").fetch_all(&new).await.unwrap();
        assert_eq!(
            folders,
            [
                ("child".into(), Some("parent".into()), 4, 123, 456),
                ("parent".into(), None, 4, 123, 456)
            ]
        );
        let file:(String,String,i64,i64,i64,Option<String>,Option<i64>)=sqlx::query_as("SELECT parent_id,sha256,version,created_at,updated_at,trash_id,restored_at FROM active_drive_files WHERE id='file'").fetch_one(&new).await.unwrap();
        assert_eq!(file, ("child".into(), digest, 7, 123, 456, None, None));
        let refs: i64 = sqlx::query_scalar("SELECT refcount FROM blobs")
            .fetch_one(&new)
            .await
            .unwrap();
        assert_eq!(refs, 1);
        let audit_after: String =
            sqlx::query_scalar("SELECT snapshot FROM audit_log WHERE action='drive.created'")
                .fetch_one(&new)
                .await
                .unwrap();
        assert_eq!(audit_before, audit_after);
        let empty: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM drive_trash)+(SELECT count(*) FROM blob_cleanup)",
        )
        .fetch_one(&new)
        .await
        .unwrap();
        assert_eq!(empty, 0);
        new.close().await;
        open(dir.path()).await.unwrap().close().await;
    }

    #[tokio::test]
    async fn folder_upgrade_preserves_existing_files_order_timestamps_and_blob_references() {
        let dir = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join(DATABASE_FILE))
            .create_if_missing(true)
            .foreign_keys(true);
        let old = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        let preceding = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                sqlx::migrate!("./migrations")
                    .migrations
                    .iter()
                    .filter(|migration| migration.version < 14)
                    .cloned()
                    .collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        preceding.run(&old).await.unwrap();
        sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at) VALUES('a1','owner','Owner','test-hash',123)").execute(&old).await.unwrap();
        let sha = "a".repeat(64);
        sqlx::query("INSERT INTO blobs(sha256,size,refcount,created_at) VALUES(?,0,2,123)")
            .bind(&sha)
            .execute(&old)
            .await
            .unwrap();
        for id in ["z-file", "a-file"] {
            sqlx::query("INSERT INTO drive_files(id,account_id,name,size,mime_type,sha256,created_at) VALUES(?,'a1','同名<文件>',0,NULL,?,123)").bind(id).bind(&sha).execute(&old).await.unwrap();
        }
        old.close().await;
        let new = open(dir.path()).await.unwrap();
        type FileState = (
            String,
            String,
            i64,
            Option<String>,
            String,
            i64,
            Option<String>,
            i64,
            Option<i64>,
        );
        let files:Vec<FileState>=sqlx::query_as("SELECT id,name,size,mime_type,sha256,created_at,parent_id,version,updated_at FROM drive_files ORDER BY rowid").fetch_all(&new).await.unwrap();
        assert_eq!(
            files,
            vec![
                (
                    "z-file".into(),
                    "同名<文件>".into(),
                    0,
                    None,
                    sha.clone(),
                    123,
                    None,
                    1,
                    None
                ),
                (
                    "a-file".into(),
                    "同名<文件>".into(),
                    0,
                    None,
                    sha.clone(),
                    123,
                    None,
                    1,
                    None
                )
            ]
        );
        let blob: (i64, i64, i64) =
            sqlx::query_as("SELECT size,refcount,created_at FROM blobs WHERE sha256=?")
                .bind(sha)
                .fetch_one(&new)
                .await
                .unwrap();
        assert_eq!(blob, (0, 2, 123));
        let violations: Vec<sqlx::sqlite::SqliteRow> = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&new)
            .await
            .unwrap();
        assert!(violations.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_data_directory_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        open(&data).await.unwrap();
        let mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[tokio::test]
    async fn strict_tables_reject_values_of_the_wrong_type() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open(dir.path()).await.unwrap();
        // 时间列只收整数。
        let error = sqlx::query(
            "INSERT INTO audit_log (action, created_at) VALUES ('probe', 'not a number')",
        )
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot store TEXT value in INTEGER column"),
            "{error}"
        );
    }
}
