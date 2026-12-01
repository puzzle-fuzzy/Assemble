//! 只观察本次进程的传输，不把计时与速率存进恢复账本。

use std::time::{Duration, Instant};

use assemble_transfer::meter::Meter;
use serde::{Deserialize, Serialize};

use super::{Registry, TransferPhase};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferStage {
    Preparing,
    Uploading,
    Downloading,
    Verifying,
    Publishing,
    Waiting,
    Receipt,
    Paused,
    Retrying,
    Complete,
    Stopped,
}

impl TransferStage {
    fn network(self) -> bool {
        matches!(self, Self::Uploading | Self::Downloading)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferMetrics {
    pub stage: TransferStage,
    pub transferred_bytes: u64,
    pub elapsed_ms: u64,
    pub bytes_per_second: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Observation {
    started: Option<Instant>,
    stage_started: Option<Instant>,
    stage: Option<TransferStage>,
    elapsed: Duration,
    running: Option<Instant>,
    meter: Option<Meter>,
    view: Option<TransferMetrics>,
    attempt: u32,
    previous_stage_ms: u64,
}

impl Observation {
    fn elapsed(&self, now: Instant) -> Duration {
        self.elapsed
            + self
                .running
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    fn stage(&mut self, stage: TransferStage, now: Instant, baseline: u64) -> bool {
        if self.stage == Some(stage) {
            return false;
        }
        let new_attempt = stage.network()
            && matches!(
                self.stage,
                None | Some(
                    TransferStage::Preparing
                        | TransferStage::Retrying
                        | TransferStage::Paused
                        | TransferStage::Publishing
                )
            );
        self.started.get_or_insert(now);
        self.previous_stage_ms = self.stage_started.map_or(0, |at| {
            u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(u64::MAX)
        });
        if let Some(at) = self.running.take() {
            self.elapsed += now.saturating_duration_since(at);
        }
        self.stage = Some(stage);
        self.stage_started = Some(now);
        if !matches!(
            stage,
            TransferStage::Paused | TransferStage::Complete | TransferStage::Stopped
        ) {
            self.running = Some(now);
        }
        if stage.network() {
            if new_attempt {
                self.attempt = self.attempt.saturating_add(1);
            }
            self.meter = Some(Meter::new(Duration::ZERO, baseline));
        }
        true
    }

    fn update(&mut self, now: Instant, size: u64) {
        let Some(stage) = self.stage else { return };
        let elapsed_ms = u64::try_from(self.elapsed(now).as_millis()).unwrap_or(u64::MAX);
        let transferred = if matches!(stage, TransferStage::Complete | TransferStage::Waiting) {
            size
        } else {
            self.meter.as_ref().map_or(0, Meter::transferred).min(size)
        };
        let bytes_per_second = if stage.network() && transferred < size {
            self.meter.as_ref().and_then(|meter| {
                meter.rate(now.saturating_duration_since(self.stage_started.unwrap_or(now)))
            })
        } else {
            None
        };
        self.view = Some(TransferMetrics {
            stage,
            transferred_bytes: transferred,
            // 秒级快照避免每次读名单都因时钟变化而广播。
            elapsed_ms: elapsed_ms / 1_000 * 1_000,
            bytes_per_second,
        });
    }
}

impl Registry {
    pub fn refresh_metrics(&mut self, now: Instant) {
        for record in &mut self.transfers {
            let stage = match record.view.phase {
                TransferPhase::InProgress => record
                    .observation
                    .stage
                    .filter(|stage| {
                        matches!(
                            stage,
                            TransferStage::Preparing
                                | TransferStage::Uploading
                                | TransferStage::Downloading
                                | TransferStage::Verifying
                                | TransferStage::Publishing
                        )
                    })
                    .unwrap_or(
                        if record.view.direction == assemble_protocol::sends::Direction::In {
                            TransferStage::Downloading
                        } else {
                            TransferStage::Preparing
                        },
                    ),
                TransferPhase::Queued if record.observation.started.is_some() => {
                    TransferStage::Retrying
                }
                TransferPhase::Paused if record.observation.started.is_some() => {
                    TransferStage::Paused
                }
                TransferPhase::Waiting if record.observation.started.is_some() => {
                    TransferStage::Waiting
                }
                TransferPhase::Complete if record.observation.started.is_some() => {
                    TransferStage::Complete
                }
                TransferPhase::Failed
                | TransferPhase::Cancelled
                | TransferPhase::Declined
                | TransferPhase::Expired
                    if record.observation.started.is_some() =>
                {
                    TransferStage::Stopped
                }
                _ => continue,
            };
            let baseline = record
                .download
                .as_ref()
                .map_or(0, assemble_device::resume::Checkpoint::offset);
            if record.observation.stage(stage, now, baseline) {
                tracing::info!(operation = %record.view.id, server_send = record.server_id(), stage = ?stage,
                    elapsed_ms = u64::try_from(record.observation.elapsed(now).as_millis()).unwrap_or(u64::MAX),
                    previous_stage_ms = record.observation.previous_stage_ms,
                    bytes = record.observation.meter.as_ref().map_or(0, Meter::transferred),
                    attempt = record.observation.attempt, failure = ?record.view.failure, "transfer stage changed");
            }
            record.observation.update(now, record.view.size);
        }
    }

    pub fn observe_stage(&mut self, id: &str, stage: TransferStage) {
        let now = Instant::now();
        if let Some(record) = self.record(id)
            && record.view.phase == TransferPhase::InProgress
        {
            let baseline = record
                .observation
                .meter
                .as_ref()
                .map_or(0, Meter::transferred);
            if record.observation.stage(stage, now, baseline) {
                tracing::info!(operation = %record.view.id, server_send = record.server_id(), stage = ?stage,
                    elapsed_ms = u64::try_from(record.observation.elapsed(now).as_millis()).unwrap_or(u64::MAX),
                    previous_stage_ms = record.observation.previous_stage_ms,
                    bytes = record.observation.meter.as_ref().map_or(0, Meter::transferred),
                    attempt = record.observation.attempt, "transfer stage changed");
            }
            record.observation.update(now, record.view.size);
        }
    }

    /// 服务器已确认的旧分片仅用于恢复基线，不计作本次上传速度。
    pub fn seed_progress(&mut self, id: &str, bytes: u64) {
        let now = Instant::now();
        if let Some(record) = self.record(id)
            && record.view.phase == TransferPhase::InProgress
        {
            record.observation.stage_started = Some(now);
            record.observation.meter =
                Some(Meter::new(Duration::ZERO, bytes.min(record.view.size)));
            record.observation.update(now, record.view.size);
        }
    }

    pub fn progress_bytes(&mut self, id: &str, bytes: u64, total: u64) {
        let now = Instant::now();
        if let Some(record) = self.record(id)
            && record.view.phase == TransferPhase::InProgress
            && total == record.view.size
        {
            if let (Some(meter), Some(started)) = (
                &mut record.observation.meter,
                record.observation.stage_started,
            ) {
                meter.observe(now.saturating_duration_since(started), bytes, total);
            }
            record.observation.update(now, total);
            let fraction = assemble_client::TransferProgress {
                transferred: bytes.min(total),
                total,
            }
            .fraction();
            if (super::percent(record.view.progress) - super::percent(fraction)).abs() >= 1.0 {
                record.view.progress = if record.cloud() {
                    fraction.min(0.99)
                } else {
                    fraction
                };
            }
        }
    }
}

pub(super) fn view(observation: &Observation) -> Option<TransferMetrics> {
    observation.view.clone()
}

#[cfg(test)]
mod tests;
