//! 用单调时间观察本次字节阶段；恢复已有的字节只作基线，不冒充网络吞吐。

use std::time::Duration;

const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const WARM_UP: Duration = Duration::from_millis(500);
const STALE_AFTER: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meter {
    started: Duration,
    sampled: Duration,
    advanced: Duration,
    baseline: u64,
    transferred: u64,
    rate: Option<u64>,
}

impl Meter {
    pub fn new(now: Duration, baseline: u64) -> Self {
        Self {
            started: now,
            sampled: now,
            advanced: now,
            baseline,
            transferred: baseline,
            rate: None,
        }
    }

    /// 合并过密回调，减轻快照和磁盘账本的压力；最后一段仍立即采用。
    pub fn observe(&mut self, now: Duration, bytes: u64, total: u64) -> bool {
        let bytes = bytes.min(total);
        if now < self.sampled || bytes < self.transferred {
            return false;
        }
        // 停顿后的首个字节重新预热，不能让旧的高速率被平滑公式复活。
        if bytes > self.transferred && now.saturating_sub(self.advanced) >= STALE_AFTER {
            *self = Self::new(now, bytes);
            return true;
        }
        let span = now.saturating_sub(self.sampled);
        if span < SAMPLE_INTERVAL && bytes != total {
            return false;
        }
        if bytes > self.transferred {
            self.advanced = now;
        }
        if !span.is_zero() {
            let rate = u128::from(bytes.saturating_sub(self.transferred)) * 1_000
                / span.as_millis().max(1);
            let current = u64::try_from(rate).unwrap_or(u64::MAX);
            self.rate = Some(self.rate.map_or(current, |old| {
                u64::try_from((u128::from(old) * 3 + u128::from(current)) / 4).unwrap_or(u64::MAX)
            }));
        }
        self.transferred = bytes;
        self.sampled = now;
        true
    }

    pub fn transferred(&self) -> u64 {
        self.transferred
    }

    pub fn rate(&self, now: Duration) -> Option<u64> {
        (self.transferred > self.baseline
            && self.sampled.saturating_sub(self.started) >= WARM_UP
            && now.saturating_sub(self.advanced) < STALE_AFTER)
            .then_some(self.rate)
            .flatten()
            .filter(|rate| *rate > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn resumed_bytes_do_not_become_a_speed_spike_and_stalls_expire() {
        let mut meter = Meter::new(ms(0), 8_000);
        assert_eq!(meter.rate(ms(600)), None);
        assert!(meter.observe(ms(1_000), 9_000, 20_000));
        assert_eq!(meter.rate(ms(1_000)), Some(1_000));
        assert_eq!(meter.rate(ms(4_000)), None);
        assert!(meter.observe(ms(4_250), 10_000, 20_000));
        assert_eq!(meter.rate(ms(4_250)), None);
        assert!(meter.observe(ms(4_750), 10_500, 20_000));
        assert_eq!(meter.rate(ms(4_750)), Some(1_000));
    }

    #[test]
    fn short_samples_regressions_and_empty_files_have_no_invented_rate() {
        let mut meter = Meter::new(ms(0), 0);
        assert!(!meter.observe(ms(10), 100, 1_000));
        assert!(meter.observe(ms(250), 500, 1_000));
        assert_eq!(meter.rate(ms(250)), None);
        assert!(!meter.observe(ms(500), 100, 1_000));
        assert!(!meter.observe(ms(100), 900, 1_000));
        assert_eq!(meter.transferred(), 500);
        let mut empty = Meter::new(ms(0), 0);
        assert!(empty.observe(ms(0), 0, 0));
        assert_eq!(empty.rate(ms(1_000)), None);
    }

    #[test]
    fn final_sample_is_adopted_without_waiting_for_the_interval() {
        let mut meter = Meter::new(ms(0), 0);
        assert!(meter.observe(ms(1), 100, 100));
        assert_eq!(meter.transferred(), 100);
        assert_eq!(meter.rate(ms(1)), None);
        assert_eq!(meter.rate(ms(1_000)), None);
    }

    #[test]
    fn a_small_trickle_after_a_long_stall_does_not_revive_the_old_fast_rate() {
        let mut meter = Meter::new(ms(0), 0);
        meter.observe(ms(1_000), 1_048_576, 10_000_000);
        assert_eq!(meter.rate(ms(1_000)), Some(1_048_576));
        meter.observe(ms(61_000), 1_049_600, 10_000_000);
        assert_eq!(meter.rate(ms(61_000)), None);
        meter.observe(ms(62_000), 1_050_624, 10_000_000);
        assert_eq!(meter.rate(ms(62_000)), Some(1_024));
    }
}
