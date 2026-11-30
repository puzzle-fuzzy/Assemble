use super::*;
use assemble_protocol::{
    device::NewDevice,
    primitives::{Platform, Timestamp},
    sites::{Site, Version},
};
use reqwest::{Client, RequestBuilder, StatusCode};
use std::{
    io::{Cursor, Write},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use zip::{ZipWriter, write::SimpleFileOptions};

fn zip(index: &str) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("dist/index.html", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(index.as_bytes()).unwrap();
    writer
        .start_file("dist/assets/main.js", SimpleFileOptions::default())
        .unwrap();
    writer
        .write_all(b"document.body.dataset.ready = 'yes'")
        .unwrap();
    writer.finish().unwrap().into_inner()
}

async fn web_account(state: &Shared, name: &str, is_admin: bool) {
    sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at,email,email_verified_at,is_super_admin) VALUES(?,?,?,'unused',1,?,1,?)")
        .bind(name).bind(name).bind(name).bind(format!("{name}@example.test")).bind(is_admin)
        .execute(&state.pool).await.unwrap();
    sqlx::query("INSERT INTO web_sessions(id,account_id,token_hash,csrf_token,created_at,expires_at) VALUES(?,?,?,?,?,?)")
        .bind(format!("session-{name}")).bind(name).bind(crate::secrets::token_digest(&format!("cookie-{name}")))
        .bind(format!("csrf-{name}")).bind(1_i64).bind(Timestamp::now().as_millis()+60_000)
        .execute(&state.pool).await.unwrap();
}

#[derive(Clone)]
struct Browser {
    http: Client,
    origin: String,
}

impl Browser {
    fn write(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.origin))
            .header("origin", &self.origin)
            .header("cookie", "assemble_web=cookie-admin")
            .header("x-csrf-token", "csrf-admin")
    }

    async fn create(&self, slug: &str) -> Site {
        self.write(reqwest::Method::POST, "/v1/admin/sites")
            .json(&serde_json::json!({"slug":slug}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn upload(&self, site: &Site, body: Vec<u8>) -> reqwest::Response {
        self.write(
            reqwest::Method::POST,
            &format!("/v1/admin/sites/{}/versions?spa=true", site.id),
        )
        .header("content-type", "application/zip")
        .body(body)
        .send()
        .await
        .unwrap()
    }

    fn publish(&self, site: &Site, version: &Version) -> RequestBuilder {
        self.write(
            reqwest::Method::PUT,
            &format!("/v1/admin/sites/{}/publication", site.id),
        )
        .json(&serde_json::json!({"revision":site.revision,"versionId":version.id}))
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn real_upload_preview_publish_rollback_and_revoke_keep_main_origin_separate() {
    let directory = tempfile::tempdir().unwrap();
    let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_addr = app.local_addr().unwrap();
    let content = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let content_addr = content.local_addr().unwrap();
    let main = ServerOrigin::parse(&format!("http://127.0.0.1:{}", app_addr.port())).unwrap();
    let public = ServerOrigin::parse(&format!("http://localhost:{}", content_addr.port())).unwrap();
    let mut config = crate::Config::development(directory.path()).with_public_origin(main.clone());
    let mut sites = Config::new(content_addr, public.clone(), &main).unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    let dev_token = "unit-test-device";
    let state_for_accounts = Arc::new(crate::http::AppState::new(pool.clone(), config.clone()));
    web_account(&state_for_accounts, "admin", true).await;
    web_account(&state_for_accounts, "member", false).await;
    let operator = crate::devices::register(
        &pool,
        "admin",
        &NewDevice {
            name: "静态发布验收".into(),
            platform: Platform::Macos,
        },
        &crate::secrets::token_digest(dev_token),
    )
    .await
    .unwrap();
    sites.operator_device = Some(operator.id.clone());
    config.sites = Some(sites);
    let state = Arc::new(crate::http::AppState::new(pool, config));
    upload::recover(&state).await.unwrap();

    let stop = CancellationToken::new();
    let app_stop = stop.clone();
    let app_router = crate::http::router(Arc::clone(&state));
    let app_task = tokio::spawn(async move {
        axum::serve(app, app_router)
            .with_graceful_shutdown(app_stop.cancelled_owned())
            .await
            .unwrap()
    });
    let content_stop = stop.clone();
    let content_service = content_router(Arc::clone(&state));
    let content_task = tokio::spawn(async move {
        axum::serve(content, content_service)
            .with_graceful_shutdown(content_stop.cancelled_owned())
            .await
            .unwrap()
    });
    let http = Client::builder().no_proxy().build().unwrap();
    let browser = Browser {
        origin: main.to_string(),
        http: http.clone(),
    };
    let management = main.join("/v1/admin/sites");
    for (cookie, expected) in [(None, 401), (Some("assemble_web=cookie-member"), 403)] {
        let mut request = http.get(management.clone()).header("origin", main.as_str());
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        assert_eq!(request.send().await.unwrap().status(), expected);
    }
    assert_eq!(
        http.get(management)
            .bearer_auth(dev_token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        browser
            .write(reqwest::Method::POST, "/v1/admin/sites")
            .header("x-csrf-token", "bad")
            .json(&serde_json::json!({"slug":"example"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    let site = browser.create("example").await;
    let live = public.join("/sites/example/");
    assert_eq!(http.get(live.clone()).send().await.unwrap().status(), 404);
    assert_eq!(
        browser.upload(&site, b"not a ZIP".to_vec()).await.status(),
        400
    );
    let first: Version = browser
        .upload(&site, zip("<!doctype html><title>one</title>"))
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let second: Version = browser
        .upload(&site, zip(r#"<!doctype html><title>two</title><script src="missing.js"></script><link rel="stylesheet" href="/assets/global.css">"#))
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first.file_count, 2);
    assert_eq!(
        first.inspection,
        assemble_protocol::sites::Inspection::default()
    );
    assert_eq!(second.inspection.root_relative, 1);
    assert!(second.inspection.missing >= 1);
    assert_ne!(first.preview_url, second.preview_url);
    assert_eq!(http.get(live.clone()).send().await.unwrap().status(), 404);
    let preview = http.get(&first.preview_url).send().await.unwrap();
    assert_eq!(preview.status(), 200);
    assert!(
        preview.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    assert!(preview.headers().get("set-cookie").is_none());
    assert!(preview.text().await.unwrap().contains("<title>one</title>"));
    assert_eq!(
        http.get(public.join("/v1/admin/sites"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        http.get(format!(
            "http://127.0.0.1:{}/sites/example/",
            content_addr.port()
        ))
        .send()
        .await
        .unwrap()
        .status(),
        404
    );
    assert_eq!(
        http.get(main.join("/healthz"))
            .header("host", format!("localhost:{}", content_addr.port()))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let main_preview = main.join(reqwest::Url::parse(&first.preview_url).unwrap().path());
    assert_eq!(http.get(main_preview).send().await.unwrap().status(), 404);

    let first_live: Site = browser
        .publish(&site, &first)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let online = http.get(live.clone()).send().await.unwrap();
    let first_etag = online.headers()["etag"].clone();
    assert!(online.text().await.unwrap().contains("<title>one</title>"));
    assert_eq!(
        browser
            .publish(&site, &second)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let second_live: Site = browser
        .publish(&first_live, &second)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let online = http
        .get(live.clone())
        .header("if-none-match", first_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(online.status(), 200);
    assert!(online.text().await.unwrap().contains("<title>two</title>"));

    let versions = main.join(&format!("/v1/sites/{}/versions", site.id));
    let assistant_history: serde_json::Value = http
        .get(versions.clone())
        .bearer_auth(dev_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(assistant_history["versions"].as_array().unwrap().len(), 2);
    assert!(!assistant_history.to_string().contains("preview"));
    let rollback: Site = http
        .put(main.join(&format!("/v1/sites/{}/publication", site.id)))
        .bearer_auth(dev_token)
        .json(&serde_json::json!({"revision":second_live.revision,"versionId":first.id}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        http.get(live.clone())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .contains("<title>one</title>")
    );
    let audit: Option<String> =
        sqlx::query_scalar("SELECT device_id FROM audit_log WHERE action='site.rolled_back'")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(audit.as_deref(), Some(operator.id.as_str()));

    let version_path = format!("/v1/admin/sites/{}/versions/{}", site.id, first.id);
    assert_eq!(
        browser
            .write(reqwest::Method::DELETE, &version_path)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let publication = format!("/v1/admin/sites/{}/publication", site.id);
    assert_eq!(
        browser
            .write(reqwest::Method::DELETE, &publication)
            .json(&serde_json::json!({"revision":rollback.revision}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(http.get(live).send().await.unwrap().status(), 404);
    assert_eq!(
        browser
            .write(reqwest::Method::DELETE, &version_path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        http.get(&first.preview_url).send().await.unwrap().status(),
        404
    );
    assert_eq!(
        http.get(&second.preview_url).send().await.unwrap().status(),
        200
    );
    sqlx::query("UPDATE accounts SET is_super_admin=0 WHERE id='admin'")
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(
        http.get(versions)
            .bearer_auth(dev_token)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    stop.cancel();
    app_task.await.unwrap();
    content_task.await.unwrap();
}

#[test]
fn configured_content_host_never_shares_the_cookie_host() {
    let origin = ServerOrigin::parse("http://127.0.0.1:8787").unwrap();
    let lookup = |key| match key {
        "ASSEMBLE_DATA_DIR" => Some("data".into()),
        "ASSEMBLE_PUBLIC_ORIGIN" => Some(origin.to_string()),
        "ASSEMBLE_SITES_ORIGIN" => Some("http://127.0.0.1:8788".into()),
        _ => None,
    };
    assert!(matches!(
        crate::Config::from_lookup(lookup),
        Err(crate::config::ConfigError::Invalid {
            variable: "ASSEMBLE_SITES_ORIGIN",
            ..
        })
    ));
}
