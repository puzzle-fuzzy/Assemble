//! 日志故障只降低诊断可用性：不持锁回调 tracing，不把底层异常正文写进降级提示。

use assemble_store::logfile::{LogFile, MAX_RECORD_BYTES};
use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};
use tracing_subscriber::fmt::MakeWriter;

const OPEN_FAILED: &[u8] = b"LOCAL_LOG_OPEN_FAILED: logs stay on stderr\n";
const WRITE_FAILED: &[u8] = b"LOCAL_LOG_WRITE_FAILED: file logging disabled; logs stay on stderr\n";
const STDERR_FAILED: &[u8] = b"LOCAL_LOG_STDERR_FAILED: logs stay in the local file\n";
const TRUNCATED: &[u8] = b"\n[LOCAL_LOG_RECORD_TRUNCATED]\n";

trait DiagnosticOutput: Send + Sync {
    fn write_all(&self, bytes: &[u8]) -> io::Result<()>;
    fn flush(&self) -> io::Result<()>;
}

struct StandardError;

impl DiagnosticOutput for StandardError {
    fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        io::stderr().write_all(bytes)
    }

    fn flush(&self) -> io::Result<()> {
        io::stderr().flush()
    }
}

#[derive(Default)]
struct Slot {
    file: Option<LogFile>,
    open_reported: bool,
    write_reported: bool,
    stderr_reported: bool,
}

/// 全局分发器先建立，Tauri 取得系统目录后才接上文件；此前仍写 stderr。
#[derive(Clone)]
pub(crate) struct Sink {
    slot: Arc<Mutex<Slot>>,
    stderr: Arc<dyn DiagnosticOutput>,
}

impl Default for Sink {
    fn default() -> Self {
        Self {
            slot: Arc::default(),
            stderr: Arc::new(StandardError),
        }
    }
}

impl Sink {
    pub(crate) fn attach(&self, opened: io::Result<LogFile>) {
        let report = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Ok(log) = opened {
                slot.file = Some(log);
                slot.open_reported = false;
                slot.write_reported = false;
                slot.stderr_reported = false;
                false
            } else {
                slot.file = None;
                let report = !slot.open_reported;
                slot.open_reported = true;
                report
            }
        };
        if report {
            // 不走 tracing；即使当前分发器就是本 Sink，也不会递归或重新获取文件锁。
            let _ = self.stderr.write_all(OPEN_FAILED);
        }
    }

    fn output(&self, bytes: &[u8], flush: bool) {
        let stderr_failed = if flush {
            self.stderr.flush()
        } else {
            self.stderr.write_all(bytes)
        }
        .is_err();
        let report = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            let mut file_failed = slot.file.as_mut().is_some_and(|file| {
                if flush {
                    file.flush()
                } else {
                    file.write(bytes)
                }
                .is_err()
            });
            if stderr_failed && !slot.stderr_reported {
                slot.stderr_reported = true;
                if !file_failed {
                    file_failed = slot
                        .file
                        .as_mut()
                        .is_some_and(|file| file.write(STDERR_FAILED).is_err());
                }
            }
            if file_failed {
                slot.file = None;
                let report = !slot.write_reported;
                slot.write_reported = true;
                report
            } else {
                false
            }
        };
        if report {
            // 文件只尝试到第一次故障；降级信号本身失败时到此为止，不能再触发日志。
            let _ = self.stderr.write_all(WRITE_FAILED);
        }
    }
}

impl<'a> MakeWriter<'a> for Sink {
    type Writer = SinkWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SinkWriter {
            sink: self,
            bytes: Vec::new(),
            truncated: false,
        }
    }
}

/// fmt 的一条记录可能分多次 write，整个 writer 共用一份有界缓冲。
pub(crate) struct SinkWriter<'a> {
    sink: &'a Sink,
    bytes: Vec<u8>,
    truncated: bool,
}

impl SinkWriter<'_> {
    fn finish(&mut self) {
        if self.truncated {
            let keep = MAX_RECORD_BYTES - TRUNCATED.len();
            let keep = std::str::from_utf8(&self.bytes[..keep])
                .map_or_else(|error| error.valid_up_to(), str::len);
            self.bytes.truncate(keep);
            self.bytes.extend_from_slice(TRUNCATED);
        }
        if !self.bytes.is_empty() {
            self.sink.output(&self.bytes, false);
            self.bytes.clear();
        }
        self.truncated = false;
    }
}

impl Write for SinkWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let keep = bytes.len().min(MAX_RECORD_BYTES - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..keep]);
        self.truncated |= keep < bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.finish();
        self.sink.output(&[], true);
        Ok(())
    }
}

impl Drop for SinkWriter<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) fn init_logging(sink: Sink) {
    use tracing_subscriber::EnvFilter;
    use tracing_subscriber::prelude::*;

    let default_level = if cfg!(debug_assertions) {
        "debug"
    } else {
        "info"
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::filter::filter_fn(|meta| {
            allowed_log_target(meta.target())
        }))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(sink),
        )
        .try_init();
}

fn allowed_log_target(target: &str) -> bool {
    target != "enigo"
        && !target.starts_with("enigo::")
        && !target.starts_with("librqbit")
        && target != "reqwest"
        && !target.starts_with("reqwest::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use tracing_subscriber::prelude::*;

    #[derive(Default)]
    struct Captured {
        bytes: Mutex<Vec<u8>>,
        failures: AtomicUsize,
    }

    impl DiagnosticOutput for Captured {
        fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
            if self.failures.load(Ordering::Relaxed) > 0 {
                return Err(io::Error::other("private-stderr-error-must-not-appear"));
            }
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        }

        fn flush(&self) -> io::Result<()> {
            if self.failures.load(Ordering::Relaxed) > 0 {
                Err(io::Error::other("private-stderr-error-must-not-appear"))
            } else {
                Ok(())
            }
        }
    }

    fn captured() -> (Sink, Arc<Captured>) {
        let stderr = Arc::new(Captured::default());
        (
            Sink {
                slot: Arc::default(),
                stderr: stderr.clone(),
            },
            stderr,
        )
    }

    #[test]
    fn late_attachment_keeps_stderr_and_file_writes_in_step() {
        let dir = tempfile::tempdir().unwrap();
        let (sink, stderr) = captured();
        writeln!(sink.make_writer(), "before").unwrap();
        sink.attach(LogFile::open(dir.path(), "desktop.log"));
        let mut writer = sink.make_writer();
        writer.write_all(b"first line\n").unwrap();
        writer.write_all(b"second line\n").unwrap();
        writer.flush().unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("desktop.log")).unwrap(),
            b"first line\nsecond line\n"
        );
        assert_eq!(
            *stderr.bytes.lock().unwrap(),
            b"before\nfirst line\nsecond line\n"
        );
    }

    #[test]
    fn filtered_targets_never_reach_either_output_even_at_trace() {
        let dir = tempfile::tempdir().unwrap();
        let (sink, stderr) = captured();
        sink.attach(LogFile::open(dir.path(), "desktop.log"));
        let subscriber = tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::new("trace"))
            .with(tracing_subscriber::filter::filter_fn(|meta| {
                allowed_log_target(meta.target())
            }))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(sink),
            );
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target:"enigo::win::win_impl", "synthetic-input-must-not-appear");
            tracing::info!(target:"enigo", "synthetic-input-must-not-appear");
            tracing::info!(target:"librqbit::torrent", "synthetic-input-must-not-appear");
            tracing::trace!(target:"reqwest::connect", "synthetic-input-must-not-appear");
            tracing::info!(target:"assemble_desktop_lib", "normal-diagnostic");
        });
        let file = std::fs::read(dir.path().join("desktop.log")).unwrap();
        assert_eq!(file, *stderr.bytes.lock().unwrap());
        let text = String::from_utf8(file).unwrap();
        assert!(!text.contains("synthetic-input"));
        assert!(text.contains("normal-diagnostic"));
    }

    #[test]
    fn oversized_multichunk_records_are_bounded_and_keep_valid_text() {
        let dir = tempfile::tempdir().unwrap();
        let (sink, stderr) = captured();
        sink.attach(LogFile::open(dir.path(), "desktop.log"));
        let mut writer = sink.make_writer();
        writer.write_all(b"prefix\n").unwrap();
        writer
            .write_all("界".repeat(MAX_RECORD_BYTES).as_bytes())
            .unwrap();
        assert!(writer.bytes.len() <= MAX_RECORD_BYTES);
        writer.flush().unwrap();
        drop(writer);
        let file = std::fs::read(dir.path().join("desktop.log")).unwrap();
        assert!(file.len() <= MAX_RECORD_BYTES);
        assert_eq!(file, *stderr.bytes.lock().unwrap());
        assert!(
            std::str::from_utf8(&file)
                .unwrap()
                .ends_with(std::str::from_utf8(TRUNCATED).unwrap())
        );
        writeln!(sink.make_writer(), "next-record").unwrap();
        assert!(
            std::fs::read_to_string(dir.path().join("desktop.log"))
                .unwrap()
                .ends_with("next-record\n")
        );
    }

    #[test]
    fn stderr_failure_does_not_prevent_file_output_or_repeat_the_failure_marker() {
        let dir = tempfile::tempdir().unwrap();
        let (sink, stderr) = captured();
        stderr.failures.store(1, Ordering::Relaxed);
        sink.attach(LogFile::open(dir.path(), "desktop.log"));
        writeln!(sink.make_writer(), "first").unwrap();
        writeln!(sink.make_writer(), "second").unwrap();
        sink.make_writer().flush().unwrap();
        let text = std::fs::read_to_string(dir.path().join("desktop.log")).unwrap();
        assert!(text.contains("first\n") && text.contains("second\n"));
        assert_eq!(text.matches("LOCAL_LOG_STDERR_FAILED").count(), 1);
        assert!(!text.contains("private-stderr"));
    }

    #[test]
    fn log_failure_child() {
        if std::env::var_os("ASSEMBLE_LOG_FAILURE_CHILD").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (sink, stderr) = captured();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_subscriber::fmt::layer().with_writer(sink.clone()));
        tracing::subscriber::with_default(subscriber, || {
            let blocked = dir.path().join("private-open-path-must-not-appear");
            std::fs::write(&blocked, b"not a directory").unwrap();
            sink.attach(LogFile::open(&blocked, "desktop.log"));
            for _ in 0..2 {
                sink.attach(Err(io::Error::other("private-open-error-must-not-appear")));
                tracing::warn!("logging-continues");
            }
            let path = dir.path().join("desktop.log");
            std::fs::write(
                &path,
                vec![b'x'; usize::try_from(assemble_store::logfile::MAX_BYTES).unwrap() - 1],
            )
            .unwrap();
            sink.attach(LogFile::open(dir.path(), "desktop.log"));
            std::fs::create_dir(dir.path().join("desktop.log.1")).unwrap();
            tracing::info!("rotation-cannot-succeed");
            assert!(sink.slot.lock().unwrap().file.is_none());
            for _ in 0..3 {
                tracing::warn!("stderr-continues");
            }
        });
        let bytes = stderr.bytes.lock().unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(text.matches("LOCAL_LOG_OPEN_FAILED").count(), 1);
        assert_eq!(text.matches("LOCAL_LOG_WRITE_FAILED").count(), 1);
        assert!(text.contains("stderr-continues"));
        assert!(!text.contains("private-open-error"));
        assert!(!text.contains("private-open-path"));
        println!("LOCAL_LOG_FAULT_PROBE_COMPLETED");
    }

    #[test]
    fn attach_and_rotation_failures_exit_without_reentrant_logging() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::log_failure_child",
                "--nocapture",
            ])
            .env("ASSEMBLE_LOG_FAILURE_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "logging fault probe failed");
                let mut output = String::new();
                child
                    .stdout
                    .take()
                    .unwrap()
                    .take(2048)
                    .read_to_string(&mut output)
                    .unwrap();
                assert!(
                    output.contains("LOCAL_LOG_FAULT_PROBE_COMPLETED"),
                    "logging fault probe did not run"
                );
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("logging fault probe exceeded its deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
