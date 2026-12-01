//! 真实 HTTP 与正文轮询分别核对诊断语义；哨兵只属于隔离夹具。
#![allow(clippy::pedantic)]

use std::collections::VecDeque;
use std::io::Write;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use assemble_server::request_log::{REQUEST_ID_HEADER, observe};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::Response;
use axum::routing::{MethodRouter, get, post};
use futures_util::future::poll_fn;
use http_body::{Frame, SizeHint};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const SENTINEL: &str = "SYNTHETIC_PRIVATE_SENTINEL_719538";

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }

    fn events(&self) -> Vec<Value> {
        self.text()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["target"] == "assemble_server::request_log")
            .collect()
    }

    fn phases(&self, id: &str) -> Vec<String> {
        self.events()
            .into_iter()
            .filter(|event| event["fields"]["request_id"] == id)
            .map(|event| event["fields"]["phase"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn wait_for(&self, id: &str, phase: &str) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while !self.phases(id).iter().any(|item| item == phase) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the response lifecycle must finish within the test deadline");
    }
}

fn channel_route(receiver: mpsc::Receiver<Result<Bytes, std::io::Error>>) -> MethodRouter {
    let receiver = Arc::new(Mutex::new(Some(receiver)));
    get(move || {
        let receiver = receiver.lock().unwrap().take().unwrap();
        async move {
            let mut response = Response::new(Body::from_stream(ReceiverStream::new(receiver)));
            response.headers_mut().insert(
                "content-type",
                HeaderValue::from_static("text/event-stream"),
            );
            response
                .headers_mut()
                .insert("connection", HeaderValue::from_static("close"));
            response
        }
    })
}

struct FramedBody(VecDeque<Frame<Bytes>>);

impl HttpBody for FramedBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Poll::Ready(self.get_mut().0.pop_front().map(Ok))
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(
            self.0
                .iter()
                .filter_map(Frame::data_ref)
                .map(|data| data.len() as u64)
                .sum(),
        )
    }
}

#[tokio::test]
async fn real_http_logs_safe_templates_and_exactly_one_body_outcome_without_changing_frames() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_env_filter("assemble_server=trace")
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let (drop_sender, drop_receiver) = mpsc::channel(1);
    let (error_sender, error_receiver) = mpsc::channel(1);
    drop_sender.send(Ok(Bytes::from(SENTINEL))).await.unwrap();
    error_sender.send(Ok(Bytes::from(SENTINEL))).await.unwrap();
    let router = Router::new()
        .route(
            "/private/{id}",
            post(|body: String| async move { (StatusCode::CREATED, body) }),
        )
        .route("/stream/drop", channel_route(drop_receiver))
        .route("/stream/error", channel_route(error_receiver))
        .layer(axum::middleware::from_fn(observe));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let shutdown = stop.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
            .unwrap();
    });
    let client = reqwest::Client::new();

    let response = client
        .post(format!("{origin}/private/{SENTINEL}?token={SENTINEL}"))
        .header(REQUEST_ID_HEADER, SENTINEL)
        .header("authorization", format!("Bearer {SENTINEL}"))
        .body(SENTINEL)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(id, SENTINEL);
    assert_eq!(response.text().await.unwrap(), SENTINEL);
    capture.wait_for(&id, "body_complete").await;
    assert_eq!(capture.phases(&id), ["response_headers", "body_complete"]);
    let event = capture
        .events()
        .into_iter()
        .find(|event| event["fields"]["request_id"] == id)
        .unwrap();
    assert_eq!(event["fields"]["route"], "/private/{id}");
    assert_eq!(event["fields"]["method"], "POST");
    assert_eq!(event["fields"]["status"], 201);

    let response = client
        .request(
            reqwest::Method::from_bytes(b"SYNTHETICMETHOD").unwrap(),
            format!("{origin}/private/{SENTINEL}"),
        )
        .send()
        .await
        .unwrap();
    let method_id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    response.bytes().await.unwrap();
    capture.wait_for(&method_id, "body_complete").await;
    assert!(
        capture
            .events()
            .iter()
            .any(|event| event["fields"]["request_id"] == method_id
                && event["fields"]["method"] == "OTHER")
    );
    let response = client
        .get(format!("{origin}/{SENTINEL}?secret={SENTINEL}"))
        .send()
        .await
        .unwrap();
    let missing_id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_ne!(id, missing_id);
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    response.bytes().await.unwrap();
    assert!(
        capture
            .events()
            .iter()
            .any(|event| event["fields"]["request_id"] == missing_id
                && event["fields"]["route"] == "unmatched")
    );

    let mut response = client
        .get(format!("{origin}/stream/drop"))
        .send()
        .await
        .unwrap();
    let dropped_id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.chunk().await.unwrap().unwrap(), SENTINEL);
    assert_eq!(capture.phases(&dropped_id), ["response_headers"]);
    drop_sender
        .send(Ok(Bytes::from_static(b"data: second\n\n")))
        .await
        .unwrap();
    assert_eq!(response.chunk().await.unwrap().unwrap(), "data: second\n\n");
    assert_eq!(capture.phases(&dropped_id), ["response_headers"]);
    drop(response);
    capture.wait_for(&dropped_id, "body_dropped").await;
    assert_eq!(
        capture.phases(&dropped_id),
        ["response_headers", "body_dropped"]
    );
    drop(drop_sender);

    let mut response = client
        .get(format!("{origin}/stream/error"))
        .send()
        .await
        .unwrap();
    let error_id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(response.chunk().await.unwrap().unwrap(), SENTINEL);
    error_sender
        .send(Err(std::io::Error::other(SENTINEL)))
        .await
        .unwrap();
    assert!(response.chunk().await.is_err());
    capture.wait_for(&error_id, "body_error").await;
    assert_eq!(
        capture.phases(&error_id),
        ["response_headers", "body_error"]
    );

    // 正文适配不能把 trailers 丢掉，也不能把精确长度变成未知。
    let framed = Router::new()
        .route(
            "/frames",
            get(|| async {
                let mut trailers = HeaderMap::new();
                trailers.insert("x-synthetic", HeaderValue::from_static(SENTINEL));
                Response::new(Body::new(FramedBody(VecDeque::from([
                    Frame::data(Bytes::from_static(b"abc")),
                    Frame::trailers(trailers),
                ]))))
            }),
        )
        .layer(axum::middleware::from_fn(observe));
    let response = framed
        .oneshot(
            Request::builder()
                .uri("/frames")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let frame_id = response.headers()[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    let mut body = response.into_body();
    assert_eq!(body.size_hint().exact(), Some(3));
    let data = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(data.into_data().unwrap(), "abc");
    assert_eq!(capture.phases(&frame_id), ["response_headers"]);
    let trailers = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
        .await
        .unwrap()
        .unwrap()
        .into_trailers()
        .unwrap();
    assert_eq!(trailers["x-synthetic"], SENTINEL);
    assert!(body.is_end_stream());
    drop(body);
    assert_eq!(
        capture.phases(&frame_id),
        ["response_headers", "body_complete"]
    );

    // 未生成响应头就取消的请求也有固定终态，不补造 HTTP 状态。
    let pending = Router::new()
        .route(
            "/pending",
            get(|| async { std::future::pending::<StatusCode>().await }),
        )
        .layer(axum::middleware::from_fn(observe));
    assert!(
        tokio::time::timeout(
            Duration::from_millis(10),
            pending.oneshot(
                Request::builder()
                    .uri("/pending")
                    .body(Body::empty())
                    .unwrap()
            )
        )
        .await
        .is_err()
    );
    assert!(
        capture
            .events()
            .iter()
            .any(|event| event["fields"]["route"] == "/pending"
                && event["fields"]["phase"] == "request_dropped"
                && event["fields"].get("status").is_none())
    );

    // 最后核对正式路由接线，不能只有测试 Router 装上中间件。
    let directory = tempfile::tempdir().unwrap();
    let mut production = assemble_server::http::TestServer::start_default(directory.path())
        .await
        .unwrap();
    let response = client
        .get(format!("{}/healthz", production.origin.as_str()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().contains_key(REQUEST_ID_HEADER));
    response.bytes().await.unwrap();
    production.stop().await;

    let logs = capture.text();
    assert!(!logs.contains(SENTINEL));
    assert!(!logs.contains("SYNTHETICMETHOD"));
    for event in capture.events() {
        let fields = event["fields"].as_object().unwrap();
        assert!(fields.keys().all(|key| {
            [
                "message",
                "request_id",
                "method",
                "route",
                "status",
                "elapsed_ms",
                "phase",
            ]
            .contains(&key.as_str())
        }));
        assert!(fields["elapsed_ms"].as_u64().is_some());
    }
    stop.cancel();
    server.await.unwrap();
}
