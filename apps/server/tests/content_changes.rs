//! 真实回环 HTTP：三台设备、网页会话和匿名读者，变化只通知有权读取的范围。
mod common;

use assemble_protocol::{
    content::ContentResource,
    events::Event,
    memo::{MemoContent, MemoCreate},
    primitives::Platform,
};
use common::*;
use reqwest::StatusCode;
use serde_json::Value;
use std::time::Duration;

struct WebFeed {
    response: reqwest::Response,
    pending: String,
}
impl WebFeed {
    async fn open(browser: &Browser, path: &str) -> Self {
        let response = browser
            .get(path)
            .header("sec-fetch-site", "same-origin")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["x-accel-buffering"], "no");
        Self {
            response,
            pending: String::new(),
        }
    }
    async fn frame(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(end) = self.pending.find("\n\n") {
                    let frame = self.pending[..end].to_owned();
                    self.pending.drain(..end + 2);
                    return frame;
                }
                let chunk = self
                    .response
                    .chunk()
                    .await
                    .unwrap()
                    .expect("stream is open");
                self.pending.push_str(std::str::from_utf8(&chunk).unwrap());
            }
        })
        .await
        .expect("frame arrives without a polling cycle")
    }
    async fn changed(&mut self, resource: ContentResource) {
        for _ in 0..20 {
            let frame = self.frame().await;
            if let Some(data) = frame.lines().find_map(|line| line.strip_prefix("data: ")) {
                let value: Value = serde_json::from_str(data).unwrap();
                if value["type"] == "content_changed"
                    && value["resource"] == serde_json::to_value(resource).unwrap()
                {
                    assert_eq!(
                        value.as_object().unwrap().len(),
                        2,
                        "no content or credentials in notification"
                    );
                    return;
                }
            }
        }
        panic!("resource change did not arrive");
    }
}
async fn device_changed(stream: &mut assemble_client::EventStream, resource: ContentResource) {
    for _ in 0..20 {
        if next_event(stream).await == (Event::ContentChanged { resource }) {
            return;
        }
    }
    panic!("device change did not arrive");
}

#[tokio::test]
async fn three_devices_and_web_receive_only_committed_account_changes_and_reconnect_can_catch_up() {
    let mut f = fixture().await;
    let windows = register(&f, 'a', "Windows", Platform::Windows).await;
    let mac = register(&f, 'b', "Mac", Platform::Macos).await;
    let phone = register(&f, 'c', "iPhone", Platform::Ios).await;
    let mut feeds = [
        windows.open_events(),
        mac.open_events(),
        phone.open_events(),
    ];
    for stream in &mut feeds {
        assert!(matches!(next_event(stream).await, Event::Hello { .. }));
    }
    let mut web = WebFeed::open(&f.browser, "/v1/changes").await;
    assert!(web.frame().await.contains("accountId"));
    let account = account_of(&f).await;
    let mut other = f.server.state.hub.subscribe("another-account");
    let public = Browser::new(f.server.origin.as_str());
    let mut anonymous = WebFeed::open(&public, "/v1/changes").await;
    assert!(anonymous.frame().await.contains("\"accountId\":null"));
    let input = MemoCreate {
        request_id: "sse-create-memo".into(),
        content: MemoContent {
            title: "私有资料".into(),
            text: "不进入 SSE 正文".into(),
        },
    };
    let memo = windows
        .memo_create(&input, &windows.options())
        .await
        .unwrap();
    for stream in &mut feeds {
        device_changed(stream, ContentResource::Memos).await;
    }
    web.changed(ContentResource::Memos).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(80), other.recv())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(80), anonymous.response.chunk())
            .await
            .is_err()
    );
    assert_eq!(mac.memo_get(&memo.id, &mac.options()).await.unwrap(), memo);
    // 写失败不发布资料变化。
    let mut changes = f.server.state.hub.subscribe(&account);
    assert!(
        windows
            .memo_remove(&memo.id, 999, &windows.options())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(80), changes.recv())
            .await
            .is_err()
    );
    drop(web);
    windows
        .memo_remove(&memo.id, memo.version, &windows.options())
        .await
        .unwrap();
    let mut reconnected = WebFeed::open(&f.browser, "/v1/changes").await;
    assert!(reconnected.frame().await.contains("event: ready"));
    assert!(mac.memo_get(&memo.id, &mac.options()).await.is_err());
    // 公开片库跨账户广播，匿名也只收到类别。
    f.server.state.hub.media_changed();
    anonymous.changed(ContentResource::Media).await;
    reconnected.changed(ContentResource::Media).await;
    for stream in &mut feeds {
        device_changed(stream, ContentResource::Media).await;
    }
    drop(feeds);
    drop(anonymous);
    drop(reconnected);
    drop(changes);
    drop(other);
    f.server.stop().await;
}

#[tokio::test]
async fn browser_feed_rejects_foreign_origins_bearers_and_unprivileged_admin_before_subscription() {
    let mut f = fixture().await;
    log_in(&f.browser).await;
    for request in [
        f.browser
            .get("/v1/changes")
            .header("origin", "https://foreign.example"),
        f.browser
            .get("/v1/changes")
            .header("sec-fetch-site", "same-site"),
        f.browser
            .get("/v1/changes")
            .header("authorization", "Bearer invalid"),
        f.browser.get("/v1/changes?admin=true"),
    ] {
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assemble_server::admin::grant_super_admin(&f.server.state.pool, EMAIL)
        .await
        .unwrap();
    let mut feed = WebFeed::open(&f.browser, "/v1/changes?admin=true").await;
    feed.frame().await;
    f.server.state.hub.admin_changed();
    feed.changed(ContentResource::Admin).await;
    // 登出后主动断开旧网页流，不能继续沿用已失效会话。
    let logout = send(f.browser.post_form("/web/logout", &[])).await;
    assert_eq!(logout.status, StatusCode::OK);
    feed.changed(ContentResource::Session).await;
    drop(feed);
    f.server.stop().await;
}

#[tokio::test]
async fn older_devices_keep_the_original_event_set_without_opting_into_content_events() {
    let mut f = fixture().await;
    let device = register(&f, 'a', "Legacy desktop", Platform::Windows).await;
    let response = f
        .browser
        .get("/v1/events")
        .bearer_auth(device.token.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut legacy = WebFeed {
        response,
        pending: String::new(),
    };
    assert!(legacy.frame().await.contains("\"type\":\"hello\""));
    assert!(
        legacy
            .frame()
            .await
            .contains("\"type\":\"devices_changed\"")
    );
    let account = account_of(&f).await;
    f.server
        .state
        .hub
        .content_changed(&account, ContentResource::Memos);
    f.server.state.hub.media_changed();
    f.server.state.hub.devices_changed(&account);
    let next = legacy.frame().await;
    assert!(next.contains("\"type\":\"devices_changed\""));
    assert!(!next.contains("content_changed"));
    drop(legacy);
    f.server.stop().await;
}
