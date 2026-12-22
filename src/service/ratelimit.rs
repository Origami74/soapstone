//! Sliding-window rate limits, in memory: a restart resets them.

use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Bucket {
    Requests(nostr::PublicKey),
    PostAttempts(nostr::PublicKey),
    BoxPosts(i64),
}

impl Bucket {
    fn window(&self) -> u64 {
        match self {
            Self::Requests(_) => 60,
            Self::PostAttempts(_) | Self::BoxPosts(_) => 3600,
        }
    }
}

#[derive(Default)]
pub(super) struct RateLimiter {
    events: HashMap<Bucket, VecDeque<u64>>,
}

impl RateLimiter {
    /// Records an event unless the bucket already holds `max` of them within
    /// its window.
    pub fn acquire(&mut self, bucket: Bucket, now: u64, max: usize) -> bool {
        let window = bucket.window();
        let events = self.events.entry(bucket).or_default();
        while events.front().is_some_and(|&t| t + window <= now) {
            events.pop_front();
        }
        if events.len() >= max {
            return false;
        }
        events.push_back(now);
        true
    }
}
