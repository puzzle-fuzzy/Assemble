//! 只记录固定分类，不从工具参数、结果正文或来客请求标识提取诊断字段。
use std::{
    cell::Cell,
    future::Future,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use rmcp::{
    ErrorData,
    model::{CallToolResponse, ErrorCode},
};
use tokio_util::sync::CancellationToken;

static NEXT_CALL: AtomicU64 = AtomicU64::new(1);
static RUN: OnceLock<String> = OnceLock::new();

tokio::task_local! {
    static FAILURE: Cell<Option<&'static str>>;
}

/// 分类来自本方枚举，不能传入远端错误原文或工具返回内容。
pub(crate) fn failure(class: &'static str) {
    let _ = FAILURE.try_with(|slot| slot.set(Some(class)));
}

fn run_id() -> &'static str {
    RUN.get_or_init(|| {
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        format!("{}-{started:x}", std::process::id())
    })
}

struct CallLog<'a> {
    tool: &'a str,
    id: u64,
    started: Instant,
    cancel: CancellationToken,
    finished: bool,
}

impl<'a> CallLog<'a> {
    fn start(tool: &'a str, cancel: CancellationToken) -> Self {
        let call = Self {
            tool,
            id: NEXT_CALL.fetch_add(1, Ordering::Relaxed),
            started: Instant::now(),
            cancel,
            finished: false,
        };
        tracing::info!(
            event = "tool_started",
            run_id = run_id(),
            call_id = call.id,
            tool = call.tool,
            "MCP tool started"
        );
        call
    }

    fn finish(&mut self, outcome: &'static str, class: &'static str) {
        self.finished = true;
        let duration_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::info!(
            event = "tool_finished",
            run_id = run_id(),
            call_id = self.id,
            tool = self.tool,
            outcome,
            error_class = class,
            duration_ms,
            "MCP tool finished"
        );
    }
}

impl Drop for CallLog<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // 中断只说明本次调用没有返回；它不能证明写入未发生或已经撤销。
            let class = if self.cancel.is_cancelled() {
                "cancelled"
            } else {
                "interrupted"
            };
            self.finish("interrupted", class);
        }
    }
}

/// 工具名必须来自本方注册路由；未知名称由调用方换成固定的 unknown。
pub(crate) async fn tool_call(
    tool: &str,
    cancel: CancellationToken,
    work: impl Future<Output = Result<CallToolResponse, ErrorData>>,
) -> Result<CallToolResponse, ErrorData> {
    let mut log = CallLog::start(tool, cancel);
    FAILURE
        .scope(Cell::new(None), async {
            let result = work.await;
            let (outcome, class) = match &result {
                Ok(CallToolResponse::Complete(result)) if result.is_error == Some(true) => {
                    ("error", FAILURE.with(Cell::get).unwrap_or("tool_error"))
                }
                Ok(CallToolResponse::Complete(_)) => ("success", "none"),
                Ok(CallToolResponse::InputRequired(_)) => ("input_required", "none"),
                Ok(CallToolResponse::Task(_)) => ("accepted", "none"),
                Ok(_) => ("unknown", "unknown_response"),
                Err(_) if tool == "unknown" => ("error", "unknown_tool"),
                Err(error) if error.code == ErrorCode::INVALID_PARAMS => {
                    ("error", "invalid_arguments")
                }
                Err(_) => ("error", "protocol_error"),
            };
            log.finish(outcome, class);
            result
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tracing::instrument::WithSubscriber;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Self;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    #[tokio::test]
    async fn dropping_an_unfinished_call_reports_interruption_once_without_claiming_rollback() {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(capture.clone())
            .finish();
        async {
            for cancelled in [false, true] {
                let token = CancellationToken::new();
                if cancelled {
                    token.cancel();
                }
                assert!(
                    tokio::time::timeout(
                        Duration::from_millis(10),
                        tool_call("assemble_planner", token, std::future::pending()),
                    )
                    .await
                    .is_err()
                );
            }
        }
        .with_subscriber(subscriber)
        .await;
        let text = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        let records: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["fields"].clone())
            .collect();
        assert_eq!(records.len(), 4);
        for pair in records.as_chunks::<2>().0 {
            assert_eq!(pair[0]["event"], "tool_started");
            assert_eq!(pair[1]["event"], "tool_finished");
            assert_eq!(pair[0]["call_id"], pair[1]["call_id"]);
            assert_eq!(pair[1]["outcome"], "interrupted");
        }
        assert_eq!(records[1]["error_class"], "interrupted");
        assert_eq!(records[3]["error_class"], "cancelled");
    }
}
