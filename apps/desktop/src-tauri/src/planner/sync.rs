//! 本机名单刷新的协调：只合并请求，不把连接状态当成名单或通知送达的证据。

use assemble_client::ClientError;
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::Planner;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

type Outcome = Result<(), ClientError>;
pub(crate) type Completion = watch::Receiver<Option<Outcome>>;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncView {
    pub last_applied_at: Option<Timestamp>,
    pub refreshing: bool,
    pub last_error: Option<SyncError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncError {
    FetchFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Request {
    id: u64,
    revision: u64,
}

#[derive(Debug, Clone)]
struct Flight {
    request: Request,
    result: watch::Sender<Option<Outcome>>,
}

// 通道的身份由请求编号唯一确定；等待者数量不属于给界面的状态变化。
impl PartialEq for Flight {
    fn eq(&self, other: &Self) -> bool {
        self.request == other.request
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Sync {
    pub view: SyncView,
    next: u64,
    revision: u64,
    active: Option<Flight>,
    queued: Option<Flight>,
}

pub(crate) struct Started {
    pub completion: Completion,
    pub drive: Option<Request>,
}

pub(crate) struct Finished {
    pub applied: Option<Planner>,
    pub next: Option<Request>,
    result: watch::Sender<Option<Outcome>>,
    outcome: Outcome,
}

impl Finished {
    /// 唤醒等待者放到视图锁外：收到结果的调用方可能马上再读快照。
    pub fn notify(self) {
        self.result.send_replace(Some(self.outcome));
    }
}

impl Sync {
    fn flight(&mut self) -> Flight {
        self.next = self.next.wrapping_add(1);
        let (result, _) = watch::channel(None);
        Flight {
            request: Request {
                id: self.next,
                revision: self.revision,
            },
            result,
        }
    }

    pub fn request(&mut self, after_change: bool) -> Started {
        if self.active.is_some() {
            if after_change && self.queued.is_none() {
                self.queued = Some(self.flight());
            }
            let flight = if after_change {
                self.queued.as_ref()
            } else {
                self.active.as_ref()
            }
            .expect("a running or queued refresh exists");
            return Started {
                completion: flight.result.subscribe(),
                drive: None,
            };
        }
        let flight = self.flight();
        let started = Started {
            completion: flight.result.subscribe(),
            drive: Some(flight.request),
        };
        self.active = Some(flight);
        self.view.refreshing = true;
        started
    }

    pub fn invalidate(&mut self) -> Started {
        // 无修订号的事件可能早已排队；只能使读取失效，不能拿它的内容覆盖较新的 HTTP。
        self.revision = self.revision.wrapping_add(1);
        self.request(true)
    }

    fn applied(&mut self, now: Timestamp) {
        self.revision = self.revision.wrapping_add(1);
        self.view.last_applied_at = Some(now);
        self.view.last_error = None;
    }

    pub fn finish(
        &mut self,
        request: Request,
        result: Result<Planner, ClientError>,
        now: Timestamp,
    ) -> Option<Finished> {
        if self.active.as_ref()?.request != request {
            return None;
        }
        let active = self.active.take()?;
        let mut applied = None;
        let outcome = if matches!(result, Err(ClientError::Cancelled)) {
            Err(ClientError::Cancelled)
        } else if request.revision == self.revision {
            match result {
                Ok(planner) => {
                    self.applied(now);
                    applied = Some(planner);
                    Ok(())
                }
                Err(error) => {
                    if error != ClientError::Cancelled {
                        self.view.last_error = Some(SyncError::FetchFailed);
                    }
                    Err(error)
                }
            }
        } else {
            // 读取开始之后收到失效信号；结果交给后续读取核实，不让旧回应更新名单或错误。
            // 这轮没有采用名单，不能向等待者谎报成功；后续读取仍由同一驱动完成。
            Err(ClientError::Cancelled)
        };
        self.active = self.queued.take().map(|mut flight| {
            flight.request.revision = self.revision;
            flight
        });
        self.view.refreshing = self.active.is_some();
        Some(Finished {
            applied,
            next: self.active.as_ref().map(|flight| flight.request),
            result: active.result,
            outcome,
        })
    }
}
