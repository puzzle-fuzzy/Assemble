//! 一次性回环服务：两台设备共享原文，跨账户隔离，条件写入不吞并发修改。
mod common;

use assemble_client::{Client, RequestOptions};
use assemble_protocol::{
    primitives::Platform,
    shared_text::{MAX_TEXT_BYTES, SharedText},
};
use common::*;
use reqwest::{StatusCode, header};
use serde_json::json;

fn input(text: &str, version: i64) -> SharedText {
    SharedText {
        text: text.into(),
        version,
    }
}

#[tokio::test]
async fn two_devices_keep_exact_text_empty_versions_and_persistence() {
    let mut fixture = fixture().await;
    let windows = register(&fixture, 'a', "Windows fixture", Platform::Windows).await;
    let mac = register(&fixture, 'b', "Mac fixture", Platform::Macos).await;
    assert_eq!(
        windows.shared_text(&windows.options()).await.unwrap(),
        SharedText::default()
    );
    assert_eq!(
        windows
            .put_shared_text(&SharedText::default(), &windows.options())
            .await
            .unwrap(),
        SharedText::default()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM shared_text")
            .fetch_one(&fixture.server.state.pool)
            .await
            .unwrap(),
        0
    );
    let text = " \t第一行\r\n<script>普通原文</script>🙂\0\n ";
    let saved = windows
        .put_shared_text(&input(text, 0), &windows.options())
        .await
        .unwrap();
    assert_eq!(saved, input(text, 1));
    assert_eq!(mac.shared_text(&mac.options()).await.unwrap(), saved);
    assert_eq!(
        mac.put_shared_text(&saved, &mac.options()).await.unwrap(),
        saved
    );
    // 丢失写响应后按 GET 读回判断；旧版本即使内容相同仍按严格 CAS 拒绝。
    let conflict = windows
        .put_shared_text(&input(text, 0), &windows.options())
        .await
        .unwrap_err();
    assert_eq!(conflict.status(), Some(409));
    assert_eq!(conflict.remote_code(), Some("VERSION_CONFLICT"));
    assert_eq!(
        windows.shared_text(&windows.options()).await.unwrap(),
        saved
    );
    let cleared = mac
        .put_shared_text(&input("", 1), &mac.options())
        .await
        .unwrap();
    assert_eq!(cleared, input("", 2));
    assert_eq!(
        windows.shared_text(&windows.options()).await.unwrap(),
        cleared
    );
    assert_eq!(
        windows
            .put_shared_text(&cleared, &windows.options())
            .await
            .unwrap(),
        cleared
    );
    let blank = windows
        .put_shared_text(&input(" \r\n\t ", 2), &windows.options())
        .await
        .unwrap();
    assert_eq!(blank, input(" \r\n\t ", 3));
    let audit: Vec<(String, String, String, Option<String>)> = sqlx::query_as("SELECT account_id,device_id,source_kind,target FROM audit_log WHERE action='shared_text.updated' ORDER BY id").fetch_all(&fixture.server.state.pool).await.unwrap();
    assert_eq!(audit.len(), 3, "重复内容与失败写入不产生修改审计");
    assert!(
        audit
            .iter()
            .all(|(_, _, source, target)| source == "device" && target.is_none())
    );
    assert_eq!(audit[0].1, windows.device.id);
    assert_eq!(audit[1].1, mac.device.id);
    assert_eq!(audit[2].1, windows.device.id);
    assert!(
        audit
            .iter()
            .all(|(account, _, _, _)| account == &audit[0].0)
    );
    fixture.server.stop().await;
    fixture.server.state.pool.close().await;
    fixture.server = assemble_server::http::TestServer::start_default(fixture.dir.path())
        .await
        .unwrap();
    let client = Client::new(fixture.server.origin.clone()).unwrap();
    client.set_bearer(Some(windows.token.clone()));
    assert_eq!(
        client
            .shared_text(&RequestOptions::new(&windows.cancel))
            .await
            .unwrap(),
        blank
    );
    fixture.server.stop().await;
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一账户隔离场景连续核对跨账户、网页、撤销与停用，保留原值对照"
)]
async fn accounts_are_isolated_and_only_effective_device_tokens_can_read_or_write() {
    let mut fixture = fixture().await;
    let owner = register(&fixture, 'a', "Owner fixture", Platform::Windows).await;
    let second = register(&fixture, 'b', "Other owner device", Platform::Macos).await;
    let saved = owner
        .put_shared_text(
            &input("ACCOUNT_PRIVATE_SYNTHETIC_TEXT", 0),
            &owner.options(),
        )
        .await
        .unwrap();
    let other = assemble_server::accounts::create(
        &fixture.server.state.pool,
        "other",
        "Other fixture",
        assemble_server::SecretString::new(PASSWORD),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE accounts SET email='other@example.test',email_verified_at=1 WHERE id=?")
        .bind(&other.id)
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    let foreign = register(&fixture, 'c', "Foreign fixture", Platform::Windows).await;
    sqlx::query("UPDATE devices SET account_id=? WHERE id=?")
        .bind(&other.id)
        .bind(&foreign.device.id)
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    assert_eq!(
        foreign.shared_text(&foreign.options()).await.unwrap(),
        SharedText::default()
    );
    assert_eq!(
        foreign
            .put_shared_text(&input("OTHER_ACCOUNT_TEXT", 0), &foreign.options())
            .await
            .unwrap(),
        input("OTHER_ACCOUNT_TEXT", 1)
    );
    assert_eq!(owner.shared_text(&owner.options()).await.unwrap(), saved);
    let http = reqwest::Client::new();
    let url = format!("{}/v1/shared-text", fixture.server.origin.as_str());
    for response in [
        http.get(&url).send().await.unwrap(),
        http.put(&url)
            .json(&input("anonymous", 0))
            .send()
            .await
            .unwrap(),
        fixture.browser.get("/v1/shared-text").send().await.unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(
            !response
                .text()
                .await
                .unwrap()
                .contains("ACCOUNT_PRIVATE_SYNTHETIC_TEXT")
        );
    }
    second
        .remove_device(&owner.device.id, &second.options())
        .await
        .unwrap();
    assert!(
        owner
            .shared_text(&owner.options())
            .await
            .unwrap_err()
            .is_unauthorized()
    );
    assert!(
        owner
            .put_shared_text(&input("revoked", 1), &owner.options())
            .await
            .unwrap_err()
            .is_unauthorized()
    );
    assert_eq!(second.shared_text(&second.options()).await.unwrap(), saved);
    sqlx::query(
        "UPDATE accounts SET suspended_at=1 WHERE id=(SELECT account_id FROM devices WHERE id=?)",
    )
    .bind(&second.device.id)
    .execute(&fixture.server.state.pool)
    .await
    .unwrap();
    assert!(
        second
            .shared_text(&second.options())
            .await
            .unwrap_err()
            .is_unauthorized()
    );
    assert!(
        second
            .put_shared_text(&input("suspended", 1), &second.options())
            .await
            .unwrap_err()
            .is_unauthorized()
    );
    assert_eq!(
        foreign.shared_text(&foreign.options()).await.unwrap(),
        input("OTHER_ACCOUNT_TEXT", 1)
    );
    fixture.server.stop().await;
}

#[tokio::test]
async fn concurrent_devices_cannot_overwrite_each_others_expected_version() {
    let mut fixture = fixture().await;
    let first = register(&fixture, 'a', "First fixture", Platform::Windows).await;
    let second = register(&fixture, 'b', "Second fixture", Platform::Macos).await;
    let a = input("first draft", 0);
    let b = input("second draft", 0);
    let first_options = first.options();
    let second_options = second.options();
    let (a, b) = tokio::join!(
        first.put_shared_text(&a, &first_options),
        second.put_shared_text(&b, &second_options)
    );
    let ((Ok(saved), Err(conflict)) | (Err(conflict), Ok(saved))) = (a, b) else {
        panic!("exactly one conditionally written draft must succeed");
    };
    assert_eq!(saved.version, 1);
    assert_eq!(conflict.status(), Some(409));
    assert_eq!(conflict.remote_code(), Some("VERSION_CONFLICT"));
    assert_eq!(first.shared_text(&first.options()).await.unwrap(), saved);
    assert_eq!(second.shared_text(&second.options()).await.unwrap(), saved);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_log WHERE action='shared_text.updated'"
        )
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap(),
        1
    );
    fixture.server.stop().await;
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一已保存原文连续核对字节边界和所有拒绝路径不改写内容"
)]
async fn utf8_limits_invalid_json_and_conflicts_preserve_the_previous_value_and_no_store() {
    let mut fixture = fixture().await;
    let device = register(&fixture, 'a', "Validation fixture", Platform::Windows).await;
    let http = reqwest::Client::new();
    let url = format!("{}/v1/shared-text", fixture.server.origin.as_str());
    // 一个标量可占四个 UTF-8 字节；字符数不是这里的长度单位。
    let maximum = input(&"🙂".repeat(MAX_TEXT_BYTES / 4), 0);
    let response = http
        .put(&url)
        .bearer_auth(device.token.expose())
        .json(&maximum)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let saved: SharedText = response.json().await.unwrap();
    assert_eq!(saved, input(&maximum.text, 1));
    for body in [
        json!({"text":maximum.text.clone()+"a","version":1}),
        json!({"text":"negative","version":-1}),
        json!({"text":"extra","version":1,"accountId":"other"}),
        json!({"text":"missing version"}),
        json!({"text":"float version","version":1.5}),
    ] {
        let response = http
            .put(&url)
            .bearer_auth(device.token.expose())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!response.text().await.unwrap().contains("🙂"));
    }
    let malformed = http
        .put(&url)
        .bearer_auth(device.token.expose())
        .body("not JSON PRIVATE_SENTINEL")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    assert_eq!(malformed.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!malformed.text().await.unwrap().contains("PRIVATE_SENTINEL"));
    let stale = http
        .put(&url)
        .bearer_auth(device.token.expose())
        .json(&input("stale draft", 0))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(stale.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        stale.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "VERSION_CONFLICT"
    );
    assert_eq!(device.shared_text(&device.options()).await.unwrap(), saved);
    // 最大数量的 JSON 六字节转义仍属于合法的 64 KiB 原文。
    let escaped = input(&"\0".repeat(MAX_TEXT_BYTES), 1);
    let saved = device
        .put_shared_text(&escaped, &device.options())
        .await
        .unwrap();
    assert_eq!(saved, input(&escaped.text, 2));
    assert_eq!(device.shared_text(&device.options()).await.unwrap(), saved);
    fixture.server.stop().await;
}
