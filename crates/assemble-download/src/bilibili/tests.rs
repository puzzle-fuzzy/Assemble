use super::*;
use axum::{Json, Router, extract::Request, routing::get};
use serde_json::json;

fn metadata() -> Value {
    json!({
        "bvid":"BV1xx411c7mD", "aid":170001, "state":0, "title":"公开测试视频",
        "rights":{"pay":0,"ugc_pay":0,"is_stein_gate":0},
        "pages":[
            {"page":1,"cid":11,"duration":10,"part":"第一段"},
            {"page":2,"cid":22,"duration":20,"part":"第二段"}
        ]
    })
}

fn playback() -> Value {
    json!({"format":"hdmp4","quality":64,"timelength":20000,
        "durl":[{"url":"https://media.example.com/video.mp4?expires=123"}]})
}

fn selected() -> Video {
    video(
        &metadata(),
        &identity(&source_url("https://www.bilibili.com/video/BV1xx411c7mD?p=2").unwrap()).unwrap(),
    )
    .unwrap()
}

#[test]
fn share_urls_accept_only_one_platform_url_and_exact_video_identity() {
    for value in [
        "https://www.bilibili.com/video/BV1xx411c7mD?p=2",
        "看看这个视频 https://b23.tv/AbCd12。",
        "https://m.bilibili.com/video/av170001/",
    ] {
        assert!(shared_url(value).is_ok());
    }
    for value in [
        "https://bilibili.com.evil.example/video/BV1xx411c7mD",
        "https://b23.tv.evil.example/AbCd12",
        "https://user:password@b23.tv/AbCd12",
        "https://www.bilibili.com:8443/video/BV1xx411c7mD",
        "https://b23.tv/one https://b23.tv/two",
    ] {
        assert!(shared_url(value).is_err());
    }
    let id = identity(&source_url("https://www.bilibili.com/video/av170001?p=2").unwrap()).unwrap();
    assert_eq!(id.parameter, "aid");
    assert_eq!(id.value, "170001");
    assert_eq!(id.page, 2);
    for value in [
        "https://evil.example/video/BV1xx411c7mD",
        "https://b23.tv/AbCd12",
        "https://www.bilibili.com/bangumi/play/ep1",
        "https://www.bilibili.com/video/BV1xx411c7mD/extra",
        "https://www.bilibili.com/video/BV1xx411c7mD?p=0",
        "https://www.bilibili.com/video/BV1xx411c7mD?p=2&p=3",
        "https://www.bilibili.com/video/BV123",
    ] {
        assert!(identity(&source_url(value).unwrap()).is_err());
    }
}

#[test]
fn multipart_selection_validates_identity_page_and_access() {
    let selected = selected();
    assert_eq!(selected.cid, 22);
    assert_eq!(selected.duration, 20);
    assert_eq!(selected.title, "公开测试视频 P2 第二段");
    let id =
        identity(&source_url("https://www.bilibili.com/video/BV1xx411c7mD?p=3").unwrap()).unwrap();
    assert!(matches!(
        video(&metadata(), &id),
        Err(DownloadError::InvalidSource)
    ));
    let id = identity(&source_url("https://www.bilibili.com/video/BV1xx411c7mD").unwrap()).unwrap();
    for field in ["pay", "ugc_pay", "is_stein_gate"] {
        let mut data = metadata();
        data["rights"][field] = json!(1);
        assert!(matches!(video(&data, &id), Err(DownloadError::Unsupported)));
    }
    let mut data = metadata();
    data["bvid"] = json!("BV13x41117TL");
    assert!(matches!(
        video(&data, &id),
        Err(DownloadError::SourceUnavailable)
    ));
    data = metadata();
    data["is_upower_exclusive"] = json!(true);
    assert!(matches!(video(&data, &id), Err(DownloadError::Unsupported)));
}

#[test]
fn complete_mp4_uses_actual_quality_and_rejects_previews_or_partial_media() {
    let resolved = stream(&playback(), selected()).unwrap();
    assert_eq!(resolved.variant.height, Some(720));
    assert_eq!(resolved.duration, 20.0);
    for patch in [
        json!({"is_preview":true}),
        json!({"timelength":6000}),
        json!({"format":"flv"}),
        json!({"durl":[{"url":"https://media.example.com/1"},{"url":"https://media.example.com/2"}]}),
        json!({"durl":[{"url":"file:///private/video.mp4"}]}),
    ] {
        let mut data = playback();
        for (key, value) in patch.as_object().unwrap() {
            data[key] = value.clone();
        }
        assert!(stream(&data, selected()).is_err());
    }
}

#[tokio::test]
async fn anonymous_api_resolves_the_selected_part_and_honors_cancellation() {
    async fn view(request: Request) -> Json<Value> {
        assert_eq!(request.headers()["referer"], REFERER);
        assert!(!request.headers().contains_key("cookie"));
        assert_eq!(request.uri().query(), Some("bvid=BV1xx411c7mD"));
        Json(json!({"code":0,"data":metadata()}))
    }
    async fn play(request: Request) -> Json<Value> {
        let url = Url::parse(&format!("http://localhost{}", request.uri())).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["cid"], "22");
        assert_eq!(query["fnval"], "1");
        assert_eq!(query["platform"], "html5");
        assert!(!request.headers().contains_key("cookie"));
        Json(json!({"code":0,"data":playback()}))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/x/web-interface/view", get(view))
                .route("/x/player/playurl", get(play)),
        )
        .await
        .unwrap();
    });
    let network = Network::test(base.clone());
    let cancel = CancellationToken::new();
    let id = || {
        identity(&source_url("https://www.bilibili.com/video/BV1xx411c7mD?p=2").unwrap()).unwrap()
    };
    let resolved = resolve_video(id(), &source_url(&base).unwrap(), &network, &cancel)
        .await
        .unwrap();
    assert_eq!(resolved.title, "公开测试视频 P2 第二段");
    assert_eq!(resolved.url.host_str(), Some("media.example.com"));
    cancel.cancel();
    assert!(matches!(
        resolve_video(id(), &source_url(&base).unwrap(), &network, &cancel).await,
        Err(DownloadError::Cancelled)
    ));
    server.abort();
}

#[tokio::test]
async fn api_denial_and_private_media_redirects_never_become_a_preview() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route(
                    "/denied",
                    get(|| async { Json(json!({"code":-101,"message":"login required"})) }),
                )
                .route(
                    "/media",
                    get(|| async {
                        axum::response::Redirect::temporary("http://127.0.0.1/private")
                    }),
                ),
        )
        .await
        .unwrap();
    });
    let network = Network::test(base.clone());
    let cancel = CancellationToken::new();
    assert!(matches!(
        api(
            &network,
            &source_url(&format!("{base}/denied")).unwrap(),
            &cancel
        )
        .await,
        Err(DownloadError::SourceUnavailable)
    ));
    let result = network
        .bytes(
            &source_url(&format!("{base}/media")).unwrap(),
            &headers(Some(REFERER)).unwrap(),
            MAX_METADATA,
            &cancel,
        )
        .await;
    assert!(matches!(result, Err(DownloadError::InvalidSource)));
    server.abort();
}
