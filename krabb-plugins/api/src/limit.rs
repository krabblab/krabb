//! A per-address request limit in fixed one-minute windows, checked before any request reaches
//! Krabb, so a flood of guesses or messages cannot tie up the host.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(60);

/// The most addresses remembered before finished windows are dropped.
const ADDRESSES: usize = 4096;

pub(crate) struct Limiter {
    rate: u32,
    windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl Limiter {
    pub fn new(rate: u32) -> Self {
        Self { rate, windows: Mutex::new(HashMap::new()) }
    }

    /// Counts one request from PEER at NOW, and whether the address is still within its rate.
    pub fn allow(&self, peer: IpAddr, now: Instant) -> bool {
        let mut windows = self.windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        if windows.len() >= ADDRESSES && !windows.contains_key(&peer) {
            windows.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);

            // A flood of new addresses waits for older windows to end, so memory stays bounded.
            if windows.len() >= ADDRESSES {
                return false;
            }
        }

        let window = windows.entry(peer).or_insert((now, 0));

        if now.duration_since(window.0) >= WINDOW {
            *window = (now, 0);
        }

        window.1 = window.1.saturating_add(1);

        window.1 <= self.rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_address_gets_its_rate_per_minute() {
        let limiter = Limiter::new(2);
        let now = Instant::now();
        let one = IpAddr::from([127, 0, 0, 1]);
        let two = IpAddr::from([127, 0, 0, 2]);

        assert!(limiter.allow(one, now));
        assert!(limiter.allow(one, now));
        assert!(!limiter.allow(one, now));
        assert!(limiter.allow(two, now));

        assert!(limiter.allow(one, now + WINDOW));
    }

    #[test]
    fn remembers_a_bounded_number_of_addresses() {
        let limiter = Limiter::new(1);
        let now = Instant::now();

        for index in 0..ADDRESSES {
            let octets = u32::try_from(index).unwrap().to_be_bytes();

            assert!(limiter.allow(IpAddr::from(octets), now));
        }

        assert!(!limiter.allow(IpAddr::from([255, 255, 255, 255]), now));
        assert!(limiter.allow(IpAddr::from([255, 255, 255, 255]), now + WINDOW));
    }
}
