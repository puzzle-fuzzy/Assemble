//! 序号属于实际捕获，不属于触发捕获的旧任务；事件与命令回执共用一条顺序。

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::Snapshot;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SnapshotRevision(u64);

impl fmt::Display for SnapshotRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Serialize for SnapshotRevision {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SnapshotRevision {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let number = text.parse::<u64>().map_err(serde::de::Error::custom)?;
        if number.to_string() != text {
            return Err(serde::de::Error::custom(
                "a snapshot revision must be a canonical decimal u64",
            ));
        }
        Ok(Self(number))
    }
}

#[derive(Default)]
pub(crate) struct Publisher {
    state: Mutex<Publication>,
    #[cfg(test)]
    hook: Mutex<Option<Hook>>,
}

#[cfg(test)]
type Hook = std::sync::Arc<dyn Fn(Stage) + Send + Sync>;

#[derive(Default)]
struct Publication {
    revision: u64,
    pending: VecDeque<Snapshot>,
    emitting: bool,
}

impl Publisher {
    pub fn capture(
        &self,
        publish: bool,
        action: impl FnOnce(SnapshotRevision) -> Snapshot,
        mut emit: impl FnMut(&Snapshot),
    ) -> Snapshot {
        #[cfg(test)]
        self.run_hook(Stage::BeforeLock);
        let (snapshot, drain) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            // 禁止回绕：旧内容绝不能因此重新排到新状态之后。
            state.revision = state
                .revision
                .checked_add(1)
                .expect("the snapshot revision exhausted u64");
            let snapshot = action(SnapshotRevision(state.revision));
            let drain = publish && !state.emitting;
            if publish {
                state.pending.push_back(snapshot.clone());
                state.emitting = true;
            }
            (snapshot, drain)
        };
        if drain {
            loop {
                let next = {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(next) = state.pending.pop_front() {
                        Some(next)
                    } else {
                        state.emitting = false;
                        None
                    }
                };
                let Some(next) = next else {
                    break;
                };
                #[cfg(test)]
                self.run_hook(Stage::BeforeEmit);
                // emit 不持发布锁：本机监听器可以同步取完整快照，或把下一条状态排进队列。
                emit(&next);
            }
        }
        snapshot
    }

    #[cfg(test)]
    fn run_hook(&self, stage: Stage) {
        let hook = self
            .hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(stage);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    BeforeLock,
    BeforeEmit,
}

#[cfg(test)]
mod tests;
