//! 上游请求节流：两次请求之间至少间隔 1 秒，避免连续切换字词时被站点限流。

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 两次上游请求之间的最小间隔。
pub(super) const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// 全局请求节流器：按请求的发送时刻排队，每次至少间隔 `interval`。
pub(super) struct Throttle {
    interval: Duration,
    last_slot: Mutex<Option<Instant>>,
}

impl Throttle {
    pub(super) const fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_slot: Mutex::new(None),
        }
    }

    /// 等到本次请求允许发送的时刻。
    ///
    /// 先在锁内预约发送时刻，再在锁外等待；并发请求因此会按先后顺序依次
    /// 放行，而不是一起醒来又同时发出去。
    pub(super) fn wait(&self) {
        let slot = self.reserve(Instant::now());
        let now = Instant::now();
        if slot > now {
            std::thread::sleep(slot - now);
        }
    }

    fn reserve(&self, now: Instant) -> Instant {
        let mut last = self
            .last_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let slot = next_slot(*last, now, self.interval);
        *last = Some(slot);
        slot
    }
}

fn next_slot(last: Option<Instant>, now: Instant, interval: Duration) -> Instant {
    match last {
        Some(last) => (last + interval).max(now),
        None => now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_request_is_sent_immediately() {
        let now = Instant::now();
        assert_eq!(next_slot(None, now, MIN_INTERVAL), now);
    }

    #[test]
    fn requests_inside_the_interval_wait_for_the_next_slot() {
        let now = Instant::now();
        let first = next_slot(None, now, MIN_INTERVAL);
        let second = next_slot(Some(first), now + Duration::from_millis(400), MIN_INTERVAL);
        assert_eq!(second, first + MIN_INTERVAL);
        assert_eq!(second.duration_since(now), Duration::from_secs(1));
    }

    #[test]
    fn requests_after_the_interval_are_not_delayed() {
        let now = Instant::now();
        let first = next_slot(None, now, MIN_INTERVAL);
        let later = now + Duration::from_millis(1500);
        assert_eq!(next_slot(Some(first), later, MIN_INTERVAL), later);
    }

    #[test]
    fn reserved_slots_are_one_interval_apart() {
        let throttle = Throttle::new(Duration::from_secs(2));
        let now = Instant::now();
        let first = throttle.reserve(now);
        let second = throttle.reserve(now);
        let third = throttle.reserve(now);
        assert_eq!(second - first, Duration::from_secs(2));
        assert_eq!(third - second, Duration::from_secs(2));
    }
}
