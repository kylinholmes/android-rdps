use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ipnet::IpNet;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_HANDSHAKE_CONCURRENCY: usize = 2;
pub const MAX_TRACKED_IPS: usize = 256;
pub const FAILURE_LOCKOUT_THRESHOLD: u32 = 5;
pub const BASE_LOCKOUT_SECS: u64 = 30;
pub const MAX_LOCKOUT_SECS: u64 = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectReason {
    IpNotInAllowlist,
    RateLimited { retry_after_secs: u64 },
    HandshakeConcurrencyFull,
}

#[derive(Debug, Clone)]
struct FailureEntry {
    consecutive_failures: u32,
    banned_until: Option<Instant>,
}

/// Pre-authentication guard enforcing `allowed_cidrs`, bounded-LRU per-IP exponential backoff,
/// and global handshake concurrency limits (`design.md` §5.1).
#[derive(Debug, Clone)]
pub struct ConnectionGuard {
    allowed_cidrs: Arc<Vec<IpNet>>,
    handshake_sem: Arc<Semaphore>,
    failures: Arc<Mutex<LruFailureTable>>,
}

#[derive(Debug)]
struct LruFailureTable {
    order: VecDeque<IpAddr>,
    map: HashMap<IpAddr, FailureEntry>,
}

impl ConnectionGuard {
    pub fn new(allowed_cidrs: Vec<IpNet>, max_concurrent_handshakes: usize) -> Self {
        Self {
            allowed_cidrs: Arc::new(allowed_cidrs),
            handshake_sem: Arc::new(Semaphore::new(max_concurrent_handshakes.max(1))),
            failures: Arc::new(Mutex::new(LruFailureTable {
                order: VecDeque::with_capacity(MAX_TRACKED_IPS),
                map: HashMap::with_capacity(MAX_TRACKED_IPS),
            })),
        }
    }

    pub fn try_admit(
        &self,
        peer_ip: IpAddr,
        now: Instant,
    ) -> Result<OwnedSemaphorePermit, RejectReason> {
        if !self.is_ip_allowed(peer_ip) {
            return Err(RejectReason::IpNotInAllowlist);
        }

        {
            let guard = self.failures.lock().unwrap();
            if let Some(entry) = guard.map.get(&peer_ip)
                && let Some(until) = entry.banned_until
                && until > now
            {
                let rem = until.duration_since(now).as_secs().max(1);
                return Err(RejectReason::RateLimited {
                    retry_after_secs: rem,
                });
            }
        }

        self.handshake_sem
            .clone()
            .try_acquire_owned()
            .map_err(|_| RejectReason::HandshakeConcurrencyFull)
    }

    pub fn record_auth_failure(&self, peer_ip: IpAddr, now: Instant) {
        let mut guard = self.failures.lock().unwrap();
        guard.touch_lru(peer_ip);

        let entry = guard.map.entry(peer_ip).or_insert(FailureEntry {
            consecutive_failures: 0,
            banned_until: None,
        });
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);

        if entry.consecutive_failures >= FAILURE_LOCKOUT_THRESHOLD {
            let exponent = (entry.consecutive_failures - FAILURE_LOCKOUT_THRESHOLD).min(4);
            let ban_secs = (BASE_LOCKOUT_SECS << exponent).min(MAX_LOCKOUT_SECS);
            entry.banned_until = Some(now + Duration::from_secs(ban_secs));
        }
    }

    pub fn record_auth_success(&self, peer_ip: IpAddr) {
        let mut guard = self.failures.lock().unwrap();
        guard.map.remove(&peer_ip);
        guard.order.retain(|&ip| ip != peer_ip);
    }

    pub fn remaining_lockout_secs(&self, peer_ip: IpAddr, now: Instant) -> Option<u64> {
        let guard = self.failures.lock().unwrap();
        let entry = guard.map.get(&peer_ip)?;
        let until = entry.banned_until?;
        if until > now {
            Some(until.duration_since(now).as_secs().max(1))
        } else {
            None
        }
    }

    pub fn is_ip_allowed(&self, ip: IpAddr) -> bool {
        if self.allowed_cidrs.is_empty() {
            return true;
        }
        let canonical = match ip {
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        self.allowed_cidrs
            .iter()
            .any(|net| net.contains(&canonical))
    }
}

impl LruFailureTable {
    fn touch_lru(&mut self, ip: IpAddr) {
        self.order.retain(|&x| x != ip);
        if !self.map.contains_key(&ip)
            && self.order.len() >= MAX_TRACKED_IPS
            && let Some(evicted) = self.order.pop_front()
        {
            self.map.remove(&evicted);
        }
        self.order.push_back(ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_cidr_allowlist_and_exponential_lockout() {
        let cidrs: Vec<IpNet> = vec!["192.168.0.0/16".parse().unwrap()];
        let guard = ConnectionGuard::new(cidrs, 2);
        let now = Instant::now();

        let bad_ip: IpAddr = "8.8.8.8".parse().unwrap();
        assert_eq!(
            guard.try_admit(bad_ip, now).unwrap_err(),
            RejectReason::IpNotInAllowlist
        );

        let lan_ip: IpAddr = "192.168.20.50".parse().unwrap();
        for _ in 0..FAILURE_LOCKOUT_THRESHOLD {
            let _permit = guard.try_admit(lan_ip, now).unwrap();
            guard.record_auth_failure(lan_ip, now);
        }

        // 5th failure locks out for 30s
        assert_eq!(
            guard
                .try_admit(lan_ip, now + Duration::from_secs(10))
                .unwrap_err(),
            RejectReason::RateLimited {
                retry_after_secs: 20
            }
        );

        // After 31s, allowed again; success clears history
        let _permit = guard
            .try_admit(lan_ip, now + Duration::from_secs(31))
            .unwrap();
        guard.record_auth_success(lan_ip);
        assert!(
            guard
                .try_admit(lan_ip, now + Duration::from_secs(31))
                .is_ok()
        );
    }
}
