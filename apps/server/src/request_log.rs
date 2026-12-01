//! 请求诊断只记录服务端生成的关联标识、路由模板与固定结果。
//!
//! 正文完成仅表示服务端输出流已读尽，不证明客户端收齐、校验或落盘。
//! 关联标识不参与身份、授权和幂等判断，也不采信客户端自报的同名请求头。

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use http_body::{Frame, SizeHint};

pub const REQUEST_ID_HEADER: &str = "x-assemble-request-id";

static PROCESS_SEED: LazyLock<u64> = LazyLock::new(|| RandomState::new().build_hasher().finish());
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// 只提供诊断关联，不包含账户、设备、时间戳或客户端传来的内容。
#[derive(Clone, Debug)]
pub struct RequestId(String);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn next() -> Self {
        let sequence = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        Self(format!("{:016x}{sequence:016x}", *PROCESS_SEED))
    }
}

fn method_class(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        Method::CONNECT => "CONNECT",
        Method::TRACE => "TRACE",
        _ => "OTHER",
    }
}

struct Observation {
    request_id: RequestId,
    method: &'static str,
    route: String,
    started: Instant,
    status: Option<StatusCode>,
    finished: bool,
}

impl Observation {
    fn record(&self, phase: &'static str) {
        let elapsed_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(status) = self.status {
            tracing::info!(
                target: "assemble_server::request_log", parent: None,
                request_id = self.request_id.as_str(),
                method = self.method, route = self.route.as_str(),
                status = status.as_u16(), elapsed_ms, phase,
                "HTTP request"
            );
        } else {
            tracing::info!(
                target: "assemble_server::request_log", parent: None,
                request_id = self.request_id.as_str(),
                method = self.method, route = self.route.as_str(),
                elapsed_ms, phase,
                "HTTP request"
            );
        }
    }

    fn finish(&mut self, phase: &'static str) {
        if !self.finished {
            self.finished = true;
            self.record(phase);
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        self.finish(if self.status.is_some() {
            "body_dropped"
        } else {
            "request_dropped"
        });
    }
}

struct ObservedBody {
    inner: Body,
    observation: Observation,
}

impl HttpBody for ObservedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_frame(cx);
        match &result {
            Poll::Ready(None) => this.observation.finish("body_complete"),
            Poll::Ready(Some(Err(_))) => this.observation.finish("body_error"),
            Poll::Ready(Some(Ok(_))) if this.inner.is_end_stream() => {
                this.observation.finish("body_complete");
            }
            _ => {}
        }
        result
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// 放在路由组装之后，以获得框架匹配的模板；未知路径统一归为 unmatched。
pub async fn observe(mut request: Request, next: Next) -> Response {
    let request_id = RequestId::next();
    let mut observation = Observation {
        request_id: request_id.clone(),
        method: method_class(request.method()),
        route: request
            .extensions()
            .get::<MatchedPath>()
            .map_or_else(|| "unmatched".to_owned(), |path| path.as_str().to_owned()),
        started: Instant::now(),
        status: None,
        finished: false,
    };
    request.extensions_mut().insert(request_id.clone());
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        REQUEST_ID_HEADER,
        HeaderValue::from_str(request_id.as_str()).expect("a generated request ID is ASCII hex"),
    );
    observation.status = Some(response.status());
    observation.record("response_headers");
    let (parts, inner) = response.into_parts();
    // 空正文可能从不被 HTTP 栈轮询；已知结束时直接记录，不能误记成中断。
    if inner.is_end_stream() {
        observation.finish("body_complete");
    }
    Response::from_parts(parts, Body::new(ObservedBody { inner, observation }))
}
