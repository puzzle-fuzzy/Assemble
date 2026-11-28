use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(10);

/// 慢节点会隔几秒才发一个块；四分之一秒的瞬时值会被远端轮询反复漏采。
pub(super) struct NetworkRate {
    samples: VecDeque<(Instant, u64)>,
}

impl NetworkRate {
    pub fn new(now: Instant) -> Self {
        Self {
            samples: VecDeque::from([(now, 0)]),
        }
    }

    pub fn observe(&mut self, now: Instant, fetched: u64) -> u64 {
        if self.samples.back().is_some_and(|(_, last)| fetched < *last) {
            // 引擎计数重置后重新起算，不能把上一段连接的累计数当成本轮流量。
            self.samples.clear();
        }
        self.samples.push_back((now, fetched));
        while self
            .samples
            .get(1)
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= WINDOW)
        {
            self.samples.pop_front();
        }
        let Some(&(start, bytes)) = self.samples.front() else {
            return 0;
        };
        let millis = now.saturating_duration_since(start).as_millis().max(1);
        u64::try_from(u128::from(fetched.saturating_sub(bytes)) * 1000 / millis).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_blocks_are_visible_between_polls_and_expire_when_idle() {
        let start = Instant::now();
        let mut rate = NetworkRate::new(start);
        for tick in 1_u64..=90 {
            let fetched = (u64::from(tick >= 16) + u64::from(tick >= 48)) * 16384;
            let speed = rate.observe(start + Duration::from_millis(tick * 250), fetched);
            if !(16..88).contains(&tick) {
                assert_eq!(speed, 0, "tick {tick}");
            } else {
                assert!(speed > 0 && speed <= 4096, "tick {tick}: {speed}");
            }
        }
        assert!(rate.samples.len() <= 42);
    }

    #[test]
    fn cache_only_samples_and_counter_reset_do_not_inflate_network_speed() {
        let start = Instant::now();
        let mut rate = NetworkRate::new(start);
        for second in 1..=30 {
            assert_eq!(rate.observe(start + Duration::from_secs(second), 0), 0);
        }
        assert_eq!(rate.observe(start + Duration::from_secs(31), 32768), 3276);
        assert_eq!(rate.observe(start + Duration::from_secs(32), 0), 0);
        assert_eq!(rate.observe(start + Duration::from_secs(33), 1024), 1024);
    }
}
