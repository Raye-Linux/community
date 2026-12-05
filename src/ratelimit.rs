//! Token buckets in memory, per key. Enough for one server; a restart
//! forgives everyone, which is fine for limits counted in seconds.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy)]
pub struct Rule {
    pub burst: f64,
    pub per_sec: f64,
}

pub const MESSAGE: Rule = Rule { burst: 5.0, per_sec: 1.0 / 1.5 };
pub const SIGN_IN: Rule = Rule { burst: 10.0, per_sec: 1.0 / 6.0 };
pub const REPORT: Rule = Rule { burst: 5.0, per_sec: 1.0 / 120.0 };
pub const FRIEND: Rule = Rule { burst: 10.0, per_sec: 1.0 / 60.0 };
pub const SEARCH: Rule = Rule { burst: 20.0, per_sec: 1.0 };
pub const MODERATE: Rule = Rule { burst: 30.0, per_sec: 1.0 / 2.0 };
pub const MATRIX_TOKEN: Rule = Rule { burst: 10.0, per_sec: 1.0 / 6.0 };

#[derive(Default)]
pub struct Limits {
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Limits {
    /// True when the action may go ahead (and is counted).
    pub fn allow(&self, key: &str, rule: Rule) -> bool {
        self.allow_at(key, rule, Instant::now())
    }

    pub fn allow_at(&self, key: &str, rule: Rule, now: Instant) -> bool {
        let mut b = self.buckets.lock().unwrap();
        if b.len() > 50_000 {
            b.retain(|_, (tokens, at)| *tokens + now.duration_since(*at).as_secs_f64() * rule.per_sec < rule.burst);
        }
        let (tokens, at) = b.entry(key.to_owned()).or_insert((rule.burst, now));
        *tokens = (*tokens + now.duration_since(*at).as_secs_f64() * rule.per_sec).min(rule.burst);
        *at = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_burst_then_a_steady_pace() {
        let l = Limits::default();
        let t = Instant::now();
        for _ in 0..5 {
            assert!(l.allow_at("a", MESSAGE, t));
        }
        assert!(!l.allow_at("a", MESSAGE, t), "the sixth at once");
        assert!(l.allow_at("b", MESSAGE, t), "another key has its own bucket");
        assert!(l.allow_at("a", MESSAGE, t + Duration::from_millis(1600)), "one more after 1.5 s");
        assert!(!l.allow_at("a", MESSAGE, t + Duration::from_millis(1700)));
    }
}
