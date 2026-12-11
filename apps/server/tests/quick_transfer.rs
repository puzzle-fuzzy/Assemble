//! 两个未登录浏览器使用短期 Cookie 交换密文，不能访问账户接口或其他房间。
#![cfg_attr(test, allow(clippy::pedantic))]

use assemble_protocol::quick_transfer::{Batch, Frame, FrameKind, Poll, Session};
use assemble_server::http::TestServer;
use reqwest::{Client, Method, RequestBuilder, StatusCode};

fn browser() -> Client {
    Client::builder()
        .cookie_store(true)
        .no_proxy()
        .build()
        .unwrap()
}
fn call(client: &Client, server: &TestServer, method: Method, path: &str) -> RequestBuilder {
    client
        .request(method, format!("{}{path}", server.origin.as_str()))
        .header("origin", server.origin.as_str())
        .header("x-assemble-quick", "1")
}

#[tokio::test]
async fn two_anonymous_browsers_pair_exchange_acknowledge_and_close_without_accounts() {
    let directory = tempfile::tempdir().unwrap();
    let mut server = TestServer::start_default(directory.path()).await.unwrap();
    let sender = browser();
    let receiver = browser();
    let stranger = browser();
    let proof = "1".repeat(64);
    let response = call(&sender, &server, Method::POST, "/v1/quick/rooms")
        .json(&serde_json::json!({ "proof": proof }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    assert!(cookie.contains("Path=/v1/quick/rooms/"));
    assert!(cookie.contains("Max-Age=120"));
    let session: Session = response.json().await.unwrap();
    let room = format!("/v1/quick/rooms/{}", session.room_id);
    let response = call(&receiver, &server, Method::POST, &format!("{room}/join"))
        .json(&serde_json::json!({ "proof": proof }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.json::<Session>().await.unwrap().paired);
    let response = call(&stranger, &server, Method::POST, &format!("{room}/join"))
        .json(&serde_json::json!({ "proof": proof }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let batch = Batch {
        frames: vec![Frame {
            sequence: 1,
            kind: FrameKind::Data,
            payload: "encrypted-test-frame".into(),
        }],
    };
    let path = format!("{room}/peers/sender/messages");
    for _ in 0..2 {
        assert_eq!(
            call(&sender, &server, Method::POST, &path)
                .json(&batch)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }
    let path = format!("{room}/peers/receiver?after=0&paired=false");
    let poll: Poll = call(&receiver, &server, Method::GET, &path)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(poll.frames.len(), 1);
    assert_eq!(poll.frames[0].payload, "encrypted-test-frame");
    let path = format!("{room}/peers/receiver?after=1&paired=false");
    let poll: Poll = call(&receiver, &server, Method::GET, &path)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(poll.frames.is_empty());
    assert_eq!(
        call(&stranger, &server, Method::GET, &path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&sender, &server, Method::GET, &path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&sender, &server, Method::GET, "/v1/me")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM accounts")
        .fetch_one(&server.state.pool)
        .await
        .unwrap();
    assert_eq!(accounts, 0);
    assert_eq!(
        call(
            &receiver,
            &server,
            Method::DELETE,
            &format!("{room}/peers/receiver")
        )
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(
            &sender,
            &server,
            Method::GET,
            &format!("{room}/peers/sender?paired=false")
        )
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::GONE
    );
    server.stop().await;
}

#[tokio::test]
async fn quick_routes_require_same_origin_and_their_own_scoped_cookie() {
    let directory = tempfile::tempdir().unwrap();
    let mut server = TestServer::start_default(directory.path()).await.unwrap();
    let client = browser();
    let url = format!("{}/v1/quick/rooms", server.origin.as_str());
    let proof = serde_json::json!({ "proof": "1".repeat(64) });
    for request in [
        client.post(&url).json(&proof),
        client
            .post(&url)
            .header("origin", "https://other.example")
            .header("x-assemble-quick", "1")
            .json(&proof),
        client
            .post(&url)
            .header("x-assemble-quick", "1")
            .json(&proof),
    ] {
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    let response = call(&client, &server, Method::POST, "/v1/quick/rooms")
        .json(&proof)
        .send()
        .await
        .unwrap();
    let first: Session = response.json().await.unwrap();
    let second_response = call(&client, &server, Method::POST, "/v1/quick/rooms")
        .json(&proof)
        .send()
        .await
        .unwrap();
    let other_cookie = second_response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let second: Session = second_response.json().await.unwrap();
    // 从另一个房间的 Cookie 值不能伪装成本房间的会话。
    let outsider = browser();
    let path = format!(
        "/v1/quick/rooms/{}/peers/sender?paired=false",
        first.room_id
    );
    assert_eq!(
        call(&outsider, &server, Method::GET, &path)
            .header("cookie", other_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&outsider, &server, Method::GET, &path)
            .bearer_auth("not-an-account-token")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    for room in [first.room_id, second.room_id] {
        call(
            &client,
            &server,
            Method::DELETE,
            &format!("/v1/quick/rooms/{room}/peers/sender"),
        )
        .send()
        .await
        .unwrap();
    }
    let config = call(&client, &server, Method::GET, "/v1/quick/config")
        .send()
        .await
        .unwrap();
    assert_eq!(config.headers()["cache-control"], "no-store");
    assert_eq!(config.headers()["referrer-policy"], "no-referrer");
    assert_eq!(config.headers()["x-content-type-options"], "nosniff");
    server.stop().await;
}

#[tokio::test]
async fn shutting_down_wakes_the_outstanding_anonymous_poll() {
    let directory = tempfile::tempdir().unwrap();
    let mut server = TestServer::start_default(directory.path()).await.unwrap();
    let client = browser();
    let session: Session = call(&client, &server, Method::POST, "/v1/quick/rooms")
        .json(&serde_json::json!({ "proof": "1".repeat(64) }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let request = call(
        &client,
        &server,
        Method::GET,
        &format!(
            "/v1/quick/rooms/{}/peers/sender?paired=false",
            session.room_id
        ),
    );
    let poll = tokio::spawn(async move { request.send().await });
    tokio::task::yield_now().await;
    server.stop().await;
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), poll)
            .await
            .is_ok()
    );
}
