//! How often something may happen: a bucket of tokens for each name, filled over time.

use std::collections::HashMap;
use std::time::Instant;

/// How many names are remembered.
const NAMES: usize = 1024;

/// A limit of `burst` at once and `per_minute` over time, for each name.
#[derive(Debug)]
pub struct Limiter {
    burst: f64,
    per_minute: f64,
    buckets: HashMap<String, (f64, Instant)>,
}

impl Limiter {
    /// A limit of `burst` at once and `per_minute` over time.
    pub fn new(burst: u32, per_minute: u32) -> Self {
        Limiter {
            burst: f64::from(burst),
            per_minute: f64::from(per_minute),
            buckets: HashMap::new(),
        }
    }

    /// Whether `name` may go ahead now, counting it when it may.
    pub fn allow(&mut self, name: &str, now: Instant) -> bool {
        let (burst, rate) = (self.burst, self.per_minute / 60.0);
        let level = move |(tokens, at): (f64, Instant)| {
            (tokens + now.saturating_duration_since(at).as_secs_f64() * rate).min(burst)
        };
        if self.buckets.len() >= NAMES && !self.buckets.contains_key(name) {
            self.buckets.retain(|_, bucket| level(*bucket) < burst);
            // Still full: many callers at once. Forget the one that asked least of late, rather
            // than grow or refuse everybody who is new.
            if self.buckets.len() >= NAMES
                && let Some(calm) = self
                    .buckets
                    .iter()
                    .max_by(|(_, a), (_, b)| level(**a).total_cmp(&level(**b)))
                    .map(|(name, _)| name.clone())
            {
                self.buckets.remove(&calm);
            }
        }
        let tokens = level(self.buckets.get(name).copied().unwrap_or((burst, now)));
        let allowed = tokens >= 1.0;
        let left = if allowed { tokens - 1.0 } else { tokens };
        self.buckets.insert(name.to_string(), (left, now));
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_burst_then_the_rate() {
        let mut limiter = Limiter::new(2, 60);
        let now = Instant::now();
        assert!(limiter.allow("a", now));
        assert!(limiter.allow("a", now));
        assert!(!limiter.allow("a", now));
        assert!(limiter.allow("b", now));
        assert!(limiter.allow("a", now + Duration::from_secs(1)));
        assert!(!limiter.allow("a", now + Duration::from_secs(1)));
    }

    #[test]
    fn many_names_do_not_grow_without_end() {
        let mut limiter = Limiter::new(1, 1);
        let now = Instant::now();
        for i in 0..NAMES * 2 {
            limiter.allow(&i.to_string(), now);
        }
        assert!(limiter.buckets.len() <= NAMES);
        // One more is not refused for what the others did.
        assert!(limiter.allow("new", now));
        assert!(limiter.allow("later", now + Duration::from_secs(120)));
    }
}
