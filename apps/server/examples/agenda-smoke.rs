//! 独立进程验收：旧 SQLite 库真实升级、HTTP 一致分页与游标隔离；不启动正式服务。
#![cfg_attr(test, allow(clippy::pedantic))]

#[cfg(debug_assertions)]
mod probe {
    use std::borrow::Cow;
    use std::collections::BTreeSet;
    use std::io::Write;
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Duration;

    use assemble_client::{Client, ClientError, RequestOptions};
    use assemble_protocol::agenda::{EntryKind, Query, Revision, SortKey, UnresolvedQuery};
    use assemble_protocol::device::NewDevice;
    use assemble_protocol::primitives::{Platform, Timestamp};
    use assemble_protocol::schedule::ReminderUpdate;
    use assemble_server::{accounts, db, devices, http::TestServer, secrets};
    use assemble_store::secret::SecretString;
    use sqlx::SqlitePool;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tokio::io::AsyncBufReadExt;
    use tokio::process::{Child, Command};
    use tokio::time::timeout;
    use tokio_util::sync::CancellationToken;

    type Result<T> = std::result::Result<T, &'static str>;
    type Ledger = Vec<(i64, Vec<u8>)>;
    const DAY: i64 = 86_400_000;
    const BUDGET: Duration = Duration::from_secs(15);
    const MARKER: &str = "assemble-owned-agenda-smoke-v1";

    struct Identity {
        id: String,
        token: SecretString,
    }

    struct Fixture {
        owner: Identity,
        other: Identity,
        start: i64,
        through: i64,
        ledger: Ledger,
    }

    #[derive(PartialEq, Eq)]
    struct Observed {
        revisions: Vec<(String, i64)>,
        notifications: Vec<(String, Option<i64>, Option<i64>)>,
        schedules: Vec<(String, i64, String, i64)>,
        reminders: Vec<(String, i64, String, i64)>,
    }

    fn at(millis: i64) -> Result<Timestamp> {
        Timestamp::from_millis(millis).ok_or("FIXTURE_TIME")
    }

    fn options(cancel: &CancellationToken) -> RequestOptions<'_> {
        RequestOptions {
            cancel,
            timeout: Some(BUDGET),
        }
    }

    async fn identity(pool: &SqlitePool, name: &str) -> Result<Identity> {
        let account = accounts::create(
            pool,
            name,
            name,
            secrets::random_token().map_err(|_| "FIXTURE_PASSWORD")?,
        )
        .await
        .map_err(|_| "FIXTURE_ACCOUNT")?;
        sqlx::query("UPDATE accounts SET email=?,email_verified_at=1 WHERE id=?")
            .bind(format!("{name}@example.test"))
            .bind(&account.id)
            .execute(pool)
            .await
            .map_err(|_| "FIXTURE_VERIFIED_ACCOUNT")?;
        let token = secrets::random_token().map_err(|_| "FIXTURE_TOKEN")?;
        devices::register(
            pool,
            &account.id,
            &NewDevice {
                name: "agenda-smoke".into(),
                platform: Platform::Macos,
            },
            &secrets::token_digest(token.expose()),
        )
        .await
        .map_err(|_| "FIXTURE_DEVICE")?;
        Ok(Identity {
            id: account.id,
            token,
        })
    }

    async fn ledger(pool: &SqlitePool) -> Result<Ledger> {
        sqlx::query_as(
            "SELECT version,checksum FROM _sqlx_migrations WHERE version<21 ORDER BY version",
        )
        .fetch_all(pool)
        .await
        .map_err(|_| "MIGRATION_LEDGER")
    }

    async fn seed(pool: &SqlitePool) -> Result<Fixture> {
        let owner = identity(pool, "agendasmokeowner").await?;
        let other = identity(pool, "agendasmokeother").await?;
        let now = Timestamp::now().as_millis();
        let start = now + 5 * DAY;
        let through = now - 20 * DAY;
        let mut tx = pool.begin().await.map_err(|_| "FIXTURE_BEGIN")?;
        sqlx::query("WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM seq WHERE n<500) \
            INSERT INTO schedules(id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) \
            SELECT printf('old-s-%03d',n),?,'old schedule',?+n*1000,'none','upcoming',1,'fixture',?,? FROM seq")
            .bind(&owner.id).bind(start).bind(now).bind(now).execute(&mut *tx).await.map_err(|_| "FIXTURE_SCHEDULES")?;
        sqlx::query("WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM seq WHERE n<500) \
            INSERT INTO reminders(id,account_id,title,due_at,status,version,created_by,created_at,updated_at) \
            SELECT printf('old-r-%03d',n),?,'old reminder',?+n*1000,'scheduled',1,'fixture',?,? FROM seq")
            .bind(&owner.id).bind(start).bind(now).bind(now).execute(&mut *tx).await.map_err(|_| "FIXTURE_REMINDERS")?;
        sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,end_at,repeat,repeat_until,status,version,created_by,created_at,updated_at) \
            VALUES('old-repeat',?,'daily series',?,?,'daily',?,'upcoming',1,'fixture',?,?)")
            .bind(&owner.id).bind(start + DAY / 2).bind(start + DAY / 2 + 3_600_000)
            .bind(start + 2 * DAY + DAY / 2).bind(now).bind(now).execute(&mut *tx).await.map_err(|_| "FIXTURE_REPEATING")?;
        // 旧 fired 记录已在调度之外，避免真实维护 tick 干扰“读取没有副作用”的对比。
        sqlx::query("WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM seq WHERE n<500) \
            INSERT INTO reminders(id,account_id,title,due_at,status,version,created_by,created_at,updated_at) \
            SELECT printf('old-unhandled-%03d',n),?,'old unhandled',?+n*1000,'fired',1,'fixture',?,? FROM seq")
            .bind(&owner.id).bind(now - 30 * DAY).bind(now - 30 * DAY).bind(now - 30 * DAY)
            .execute(&mut *tx).await.map_err(|_| "FIXTURE_UNHANDLED")?;
        for (id, due, status) in [
            ("after-cutoff", now - 10 * DAY, "fired"),
            ("already-handled", now - 30 * DAY, "dismissed"),
        ] {
            sqlx::query("INSERT INTO reminders(id,account_id,title,due_at,status,version,created_by,created_at,updated_at) VALUES(?,?,'excluded',?,?,1,'fixture',?,?)")
                .bind(id).bind(&owner.id).bind(due).bind(status).bind(now).bind(now)
                .execute(&mut *tx).await.map_err(|_| "FIXTURE_EXCLUDED")?;
        }
        sqlx::query("INSERT INTO notifications(id,account_id,kind,title,reminder_id,raised_at) VALUES('old-note',?,'reminder','fixture notification','old-unhandled-000',?)")
            .bind(&owner.id).bind(now - DAY).execute(&mut *tx).await.map_err(|_| "FIXTURE_NOTIFICATION")?;
        tx.commit().await.map_err(|_| "FIXTURE_COMMIT")?;
        Ok(Fixture {
            owner,
            other,
            start,
            through,
            ledger: ledger(pool).await?,
        })
    }

    async fn old_database(directory: &Path) -> Result<Fixture> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(directory.join(db::DATABASE_FILE))
                    .create_if_missing(true)
                    .foreign_keys(true),
            )
            .await
            .map_err(|_| "OLD_DATABASE_OPEN")?;
        let result = async {
            let migrations = sqlx::migrate::Migrator {
                migrations: Cow::Owned(
                    sqlx::migrate!("./migrations")
                        .migrations
                        .iter()
                        .filter(|migration| migration.version < 21)
                        .cloned()
                        .collect(),
                ),
                ..sqlx::migrate::Migrator::DEFAULT
            };
            migrations
                .run(&pool)
                .await
                .map_err(|_| "OLD_DATABASE_MIGRATE")?;
            if !migrations
                .migrations
                .iter()
                .any(|migration| migration.version == 20)
            {
                return Err("OLD_BASELINE_REQUIRES_20");
            }
            seed(&pool).await
        }
        .await;
        pool.close().await;
        result
    }

    async fn observed(pool: &SqlitePool) -> Result<Observed> {
        Ok(Observed {
            revisions: sqlx::query_as("SELECT id,planner_revision FROM accounts ORDER BY id")
                .fetch_all(pool)
                .await
                .map_err(|_| "OBSERVE_REVISION")?,
            notifications: sqlx::query_as(
                "SELECT id,read_at,invalidated_at FROM notifications ORDER BY id",
            )
            .fetch_all(pool)
            .await
            .map_err(|_| "OBSERVE_NOTIFICATIONS")?,
            schedules: sqlx::query_as(
                "SELECT id,version,status,updated_at FROM schedules ORDER BY id",
            )
            .fetch_all(pool)
            .await
            .map_err(|_| "OBSERVE_SCHEDULES")?,
            reminders: sqlx::query_as(
                "SELECT id,version,status,updated_at FROM reminders ORDER BY id",
            )
            .fetch_all(pool)
            .await
            .map_err(|_| "OBSERVE_REMINDERS")?,
        })
    }

    fn expected(start: i64) -> Result<Vec<SortKey>> {
        let mut keys = Vec::new();
        for index in 0..501 {
            for (kind, prefix) in [
                (EntryKind::Schedule, "old-s"),
                (EntryKind::Reminder, "old-r"),
            ] {
                keys.push(SortKey {
                    at: at(start + index * 1000)?,
                    kind,
                    id: format!("{prefix}-{index:03}"),
                });
            }
        }
        for day in 0..3 {
            keys.push(SortKey {
                at: at(start + DAY / 2 + day * DAY)?,
                kind: EntryKind::Schedule,
                id: "old-repeat".into(),
            });
        }
        keys.sort();
        Ok(keys)
    }

    async fn pages(client: &Client, input: &Query) -> Result<(Vec<SortKey>, Revision, String)> {
        let mut query = input.clone();
        let mut keys = Vec::new();
        let mut revision = None;
        let mut first_cursor = None;
        let mut unique = BTreeSet::new();
        let cancel = CancellationToken::new();
        for _ in 0..64 {
            let page = client
                .planner_agenda(&query, &options(&cancel))
                .await
                .map_err(|_| "AGENDA_HTTP")?;
            if page.query != input.normalized()
                || page.entries.len() > usize::from(input.page_size)
                || revision.is_some_and(|seen| seen != page.revision)
            {
                return Err("AGENDA_PAGE_CONTRACT");
            }
            revision = Some(page.revision);
            for entry in page.entries {
                let key = entry.sort_key();
                if keys.last().is_some_and(|previous| previous >= &key)
                    || !unique.insert(key.clone())
                {
                    return Err("AGENDA_DUPLICATE_OR_ORDER");
                }
                keys.push(key);
            }
            first_cursor = first_cursor.or_else(|| page.next_cursor.clone());
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                return Ok((
                    keys,
                    page.revision,
                    first_cursor.ok_or("AGENDA_EXPECTS_MULTIPLE_PAGES")?,
                ));
            }
        }
        Err("AGENDA_PAGE_LIMIT")
    }

    async fn unhandled(client: &Client, fixture: &Fixture) -> Result<()> {
        let mut query = UnresolvedQuery::new(at(fixture.through)?);
        query.page_size = 41;
        let normalized = query.normalized();
        let mut ids = Vec::new();
        let mut revision = None;
        let cancel = CancellationToken::new();
        for _ in 0..32 {
            let page = client
                .unhandled_reminders(&query, &options(&cancel))
                .await
                .map_err(|_| "UNHANDLED_HTTP")?;
            if page.query != normalized
                || page.entries.len() > 41
                || revision.is_some_and(|seen| seen != page.revision)
            {
                return Err("UNHANDLED_PAGE_CONTRACT");
            }
            revision = Some(page.revision);
            for item in page.entries {
                if item.due_at.as_millis() > fixture.through {
                    return Err("UNHANDLED_FIXED_CUTOFF");
                }
                ids.push(item.id);
            }
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                let expected: Vec<String> = (0..501)
                    .map(|index| format!("old-unhandled-{index:03}"))
                    .collect();
                return if ids == expected {
                    Ok(())
                } else {
                    Err("UNHANDLED_INCOMPLETE")
                };
            }
        }
        Err("UNHANDLED_PAGE_LIMIT")
    }

    fn rejection<T>(result: std::result::Result<T, ClientError>, status: u16, code: &str) -> bool {
        matches!(result, Err(ClientError::Http { status: actual, remote_code: Some(actual_code) }) if actual == status && actual_code == code)
    }

    async fn invalidation(
        owner: &Client,
        other: &Client,
        query: &Query,
        cursor: String,
        previous: Revision,
        mut expected: Vec<SortKey>,
    ) -> Result<()> {
        let cancel = CancellationToken::new();
        let old = Query {
            cursor: Some(cursor),
            ..query.clone()
        };
        if !rejection(
            other.planner_agenda(&old, &options(&cancel)).await,
            400,
            "INVALID_CURSOR",
        ) {
            return Err("CROSS_ACCOUNT_CURSOR");
        }
        let current = owner
            .reminder("old-r-500", &options(&cancel))
            .await
            .map_err(|_| "MUTATION_READ")?;
        let mut content = current.content;
        content.due_at = at(query.until.as_millis() + DAY)?;
        owner
            .update_reminder(
                "old-r-500",
                &ReminderUpdate {
                    version: current.version,
                    content,
                },
                &options(&cancel),
            )
            .await
            .map_err(|_| "CONCURRENT_MUTATION")?;
        if !rejection(
            owner.planner_agenda(&old, &options(&cancel)).await,
            409,
            "QUERY_STALE",
        ) {
            return Err("CURSOR_MUST_BECOME_STALE");
        }
        expected.retain(|key| key.id != "old-r-500");
        let (actual, revision, _) = pages(owner, query).await?;
        if actual != expected || revision <= previous {
            return Err("RESTART_AFTER_STALE_INCOMPLETE");
        }
        Ok(())
    }

    fn client(origin: &assemble_client::ServerOrigin, identity: &Identity) -> Result<Client> {
        let client = Client::new(origin.clone()).map_err(|_| "HTTP_CLIENT")?;
        client.set_bearer(Some(identity.token.clone()));
        Ok(client)
    }

    async fn checks(
        pool: &SqlitePool,
        origin: &assemble_client::ServerOrigin,
        fixture: &Fixture,
    ) -> Result<()> {
        let installed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM _sqlx_migrations WHERE version=21 AND success=1",
        )
        .fetch_one(pool)
        .await
        .map_err(|_| "MIGRATION_21")?;
        if installed != 1 || ledger(pool).await? != fixture.ledger {
            return Err("OLD_CHECKSUMS_OR_UPGRADE");
        }
        let before = observed(pool).await?;
        if before.revisions.iter().any(|(_, revision)| *revision != 0) {
            return Err("OLD_REVISION_INITIALIZATION");
        }
        let owner = client(origin, &fixture.owner)?;
        let other = client(origin, &fixture.other)?;
        let mut query = Query::new(at(fixture.start)?, at(fixture.start + 3 * DAY)?);
        query.page_size = 73;
        let expected = expected(fixture.start)?;
        let (actual, revision, cursor) = pages(&owner, &query).await?;
        if actual != expected || actual.len() <= 500 || revision != Revision::ZERO {
            return Err("AGENDA_INCOMPLETE");
        }
        unhandled(&owner, fixture).await?;
        if observed(pool).await? != before {
            return Err("READ_HAS_DATABASE_SIDE_EFFECTS");
        }
        invalidation(&owner, &other, &query, cursor, revision, expected).await
    }

    async fn stop_child(child: &mut Child) -> Result<()> {
        match timeout(Duration::from_secs(8), child.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(_) => Err("SERVER_CHILD_EXIT"),
            Err(_) => {
                timeout(BUDGET, child.kill())
                    .await
                    .map_err(|_| "SERVER_CHILD_KILL_TIMEOUT")?
                    .map_err(|_| "SERVER_CHILD_KILL")?;
                Err("SERVER_CHILD_DID_NOT_STOP")
            }
        }
    }

    async fn process(directory: &Path, fixture: &Fixture) -> Result<()> {
        let executable = std::env::current_exe().map_err(|_| "FIXTURE_EXECUTABLE")?;
        let mut child = Command::new(executable)
            .arg("--fixture-server")
            .arg(directory)
            .env_clear()
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "SERVER_CHILD_START")?;
        let input = child.stdin.take();
        let mut observation_pool = None;
        let result = timeout(Duration::from_secs(90), async {
            if input.is_none() {
                return Err("SERVER_CHILD_STDIN");
            }
            let output = child.stdout.take().ok_or("SERVER_CHILD_STDOUT")?;
            let mut output = tokio::io::BufReader::new(output);
            let mut line = String::new();
            timeout(BUDGET, output.read_line(&mut line))
                .await
                .map_err(|_| "SERVER_ORIGIN_TIMEOUT")?
                .map_err(|_| "SERVER_ORIGIN_READ")?;
            let spelling = line.trim();
            if line.len() > 128
                || !spelling
                    .strip_prefix("http://127.0.0.1:")
                    .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port != 0))
            {
                return Err("SERVER_LOOPBACK_ONLY");
            }
            let origin = spelling.parse().map_err(|_| "SERVER_ORIGIN")?;
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(
                    SqliteConnectOptions::new()
                        .filename(directory.join(db::DATABASE_FILE))
                        .read_only(true)
                        .busy_timeout(Duration::from_secs(5)),
                )
                .await
                .map_err(|_| "OBSERVATION_DATABASE_OPEN")?;
            observation_pool = Some(pool);
            checks(
                observation_pool
                    .as_ref()
                    .ok_or("OBSERVATION_DATABASE_MISSING")?,
                &origin,
                fixture,
            )
            .await
        })
        .await
        .map_err(|_| "SMOKE_TIMEOUT")
        .and_then(std::convert::identity);
        let pool_closed = if let Some(pool) = observation_pool {
            timeout(BUDGET, pool.close())
                .await
                .map_err(|_| "OBSERVATION_DATABASE_CLOSE_TIMEOUT")
        } else {
            Ok(())
        };
        drop(input);
        result.and(stop_child(&mut child).await).and(pool_closed)
    }

    pub async fn parent() -> Result<()> {
        let directory = tempfile::Builder::new()
            .prefix("assemble-agenda-smoke-")
            .tempdir()
            .map_err(|_| "FIXTURE_DIRECTORY")?;
        let result = async {
            std::fs::write(directory.path().join("agenda-smoke.fixture"), MARKER)
                .map_err(|_| "FIXTURE_MARKER_WRITE")?;
            let fixture = old_database(directory.path()).await?;
            process(directory.path(), &fixture).await
        }
        .await;
        result.and(directory.close().map_err(|_| "FIXTURE_DIRECTORY_REMOVE"))
    }

    pub async fn child(directory: &Path) -> Result<()> {
        if !directory.is_absolute()
            || !directory
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("assemble-agenda-smoke-"))
            || !std::fs::symlink_metadata(directory)
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
            || !std::fs::read_to_string(directory.join("agenda-smoke.fixture"))
                .is_ok_and(|marker| marker == MARKER)
        {
            return Err("OWNED_FIXTURE_DIRECTORY_REQUIRED");
        }
        let mut server = TestServer::start_default(directory)
            .await
            .map_err(|_| "SERVER_CHILD_UPGRADE")?;
        let result = async {
            println!("{}", server.origin.as_str());
            std::io::stdout()
                .flush()
                .map_err(|_| "SERVER_ORIGIN_WRITE")?;
            timeout(
                Duration::from_secs(120),
                tokio::io::copy(&mut tokio::io::stdin(), &mut tokio::io::sink()),
            )
            .await
            .map_err(|_| "SERVER_PARENT_EOF_TIMEOUT")?
            .map_err(|_| "SERVER_PARENT_EOF")?;
            Ok(())
        }
        .await;
        server.stop().await;
        let closed = timeout(BUDGET, server.state.pool.close())
            .await
            .map_err(|_| "SERVER_DATABASE_CLOSE_TIMEOUT");
        result.and(closed)
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(not(debug_assertions))]
    {
        eprintln!("agenda-smoke requires a debug fixture build");
        std::process::ExitCode::FAILURE
    }
    #[cfg(debug_assertions)]
    {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let child = arguments.len() == 2 && arguments[0] == "--fixture-server";
        if !arguments.is_empty() && !child {
            eprintln!("usage: agenda-smoke");
            return std::process::ExitCode::FAILURE;
        }
        let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        else {
            eprintln!("agenda-smoke failed: FIXTURE_RUNTIME");
            return std::process::ExitCode::FAILURE;
        };
        let result = runtime.block_on(async {
            if child {
                probe::child(std::path::Path::new(&arguments[1])).await
            } else {
                probe::parent().await
            }
        });
        match result {
            Ok(()) => {
                if !child {
                    println!(
                        "{{\"scope\":\"owned-server-process-and-old-sqlite\",\"checks\":[\"migration-checksums\",\"over-500-complete-pages\",\"fixed-cutoff-unhandled\",\"read-without-effects\",\"foreign-cursor\",\"stale-cursor-restart\"],\"cleanedUp\":true}}"
                    );
                }
                std::process::ExitCode::SUCCESS
            }
            Err(stage) => {
                eprintln!("agenda-smoke failed: {stage}");
                std::process::ExitCode::FAILURE
            }
        }
    }
}
