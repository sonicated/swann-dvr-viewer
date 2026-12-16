//! Per-tile live stream state machine (design decision 5).
//!
//! Connecting -> Live -> Stale -> Reconnecting -> Offline, plus a terminal
//! Error for authentication/permission failures. The machine is pure: the
//! caller feeds it events with the current time and performs the returned
//! [`TileAction`]s (opening or closing the tile's stream session).

use std::time::{Duration, Instant};

use crate::error::BackendError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TilePolicy {
    /// No frame for this long: stop showing LIVE.
    pub stale_after: Duration,
    /// No frame for this long while live: treat the session as failed.
    pub read_timeout: Duration,
    /// No first frame for this long after opening: treat as failed.
    pub connect_timeout: Duration,
    pub backoff_initial: Duration,
    /// Retry delays double up to this cap and stay there.
    pub backoff_max: Duration,
    /// Consecutive failures after which the tile is shown Offline. Retries
    /// continue at the capped delay so the picture returns with the camera.
    pub offline_after: u32,
}

impl Default for TilePolicy {
    fn default() -> Self {
        Self {
            stale_after: Duration::from_secs(3),
            read_timeout: Duration::from_secs(15),
            connect_timeout: Duration::from_secs(5),
            backoff_initial: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            offline_after: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileState {
    Idle,
    Connecting {
        since: Instant,
    },
    Live {
        last_frame: Instant,
    },
    Stale {
        last_frame: Instant,
    },
    Reconnecting {
        attempt: u32,
        retry_at: Instant,
        reason: String,
    },
    Offline {
        retry_at: Instant,
        reason: String,
    },
    /// Terminal: no automatic retry until credentials change.
    Error(BackendError),
}

/// What the caller must do to the tile's stream session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileAction {
    Open,
    Close,
}

#[derive(Debug, Clone)]
pub struct TileMachine {
    policy: TilePolicy,
    state: TileState,
    failures: u32,
}

impl TileMachine {
    pub fn new(policy: TilePolicy) -> Self {
        Self {
            policy,
            state: TileState::Idle,
            failures: 0,
        }
    }

    pub fn state(&self) -> &TileState {
        &self.state
    }

    /// Only a tile receiving fresh frames may show the LIVE indicator.
    pub fn is_live(&self) -> bool {
        matches!(self.state, TileState::Live { .. })
    }

    pub fn start(&mut self, now: Instant) -> Option<TileAction> {
        match self.state {
            TileState::Idle => {
                self.failures = 0;
                self.state = TileState::Connecting { since: now };
                Some(TileAction::Open)
            }
            _ => None,
        }
    }

    /// The tile is no longer visible or wanted.
    pub fn stop(&mut self) -> Option<TileAction> {
        let had_session = self.has_session();
        self.state = TileState::Idle;
        self.failures = 0;
        had_session.then_some(TileAction::Close)
    }

    pub fn frame(&mut self, now: Instant) {
        if self.has_session() {
            self.failures = 0;
            self.state = TileState::Live { last_frame: now };
        }
        // Otherwise a late frame from a closed session: ignore it.
    }

    pub fn failure(&mut self, err: BackendError, now: Instant) -> Option<TileAction> {
        if !self.has_session() {
            return None;
        }
        if err.is_terminal_auth() {
            self.state = TileState::Error(err);
            return Some(TileAction::Close);
        }
        self.failures = self.failures.saturating_add(1);
        let retry_at = now + self.backoff(self.failures);
        let reason = err.to_string();
        self.state = if self.failures >= self.policy.offline_after {
            TileState::Offline { retry_at, reason }
        } else {
            TileState::Reconnecting {
                attempt: self.failures,
                retry_at,
                reason,
            }
        };
        Some(TileAction::Close)
    }

    /// Advance timers. Call periodically (for example once per UI frame).
    pub fn tick(&mut self, now: Instant) -> Option<TileAction> {
        match self.state {
            TileState::Connecting { since }
                if now.saturating_duration_since(since) >= self.policy.connect_timeout =>
            {
                self.failure(
                    BackendError::Timeout("no video within connect timeout".into()),
                    now,
                )
            }
            TileState::Live { last_frame } | TileState::Stale { last_frame } => {
                let idle = now.saturating_duration_since(last_frame);
                if idle >= self.policy.read_timeout {
                    self.failure(
                        BackendError::Timeout("no video within read timeout".into()),
                        now,
                    )
                } else {
                    if idle >= self.policy.stale_after {
                        self.state = TileState::Stale { last_frame };
                    }
                    None
                }
            }
            TileState::Reconnecting { retry_at, .. } | TileState::Offline { retry_at, .. }
                if now >= retry_at =>
            {
                self.state = TileState::Connecting { since: now };
                Some(TileAction::Open)
            }
            _ => None,
        }
    }

    /// The user corrected the credentials: leave a terminal error and retry.
    pub fn credentials_changed(&mut self, now: Instant) -> Option<TileAction> {
        if matches!(self.state, TileState::Error(_)) {
            self.failures = 0;
            self.state = TileState::Connecting { since: now };
            Some(TileAction::Open)
        } else {
            None
        }
    }

    fn has_session(&self) -> bool {
        matches!(
            self.state,
            TileState::Connecting { .. } | TileState::Live { .. } | TileState::Stale { .. }
        )
    }

    /// Delay before retry `attempt` (1-based): doubling, capped.
    fn backoff(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(16);
        self.policy
            .backoff_initial
            .saturating_mul(1u32 << shift)
            .min(self.policy.backoff_max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn live_tile(t0: Instant) -> TileMachine {
        let mut m = TileMachine::new(TilePolicy::default());
        assert_eq!(m.start(t0), Some(TileAction::Open));
        m.frame(t0);
        m
    }

    fn net_err() -> BackendError {
        BackendError::Unreachable("connection reset".into())
    }

    #[test]
    fn connect_then_live() {
        let t0 = Instant::now();
        let mut m = TileMachine::new(TilePolicy::default());
        assert!(!m.is_live());
        assert_eq!(m.start(t0), Some(TileAction::Open));
        assert_eq!(m.state(), &TileState::Connecting { since: t0 });
        assert!(!m.is_live());
        m.frame(t0 + s(1));
        assert!(m.is_live());
        // A second start while running does nothing.
        assert_eq!(m.start(t0 + s(2)), None);
    }

    #[test]
    fn stale_frames_are_not_shown_as_live() {
        let t0 = Instant::now();
        let mut m = live_tile(t0);
        assert_eq!(m.tick(t0 + s(2)), None);
        assert!(m.is_live());
        assert_eq!(m.tick(t0 + s(3)), None);
        assert_eq!(m.state(), &TileState::Stale { last_frame: t0 });
        assert!(!m.is_live());
        m.frame(t0 + s(4));
        assert!(m.is_live());
    }

    #[test]
    fn stall_past_read_timeout_reconnects() {
        let t0 = Instant::now();
        let mut m = live_tile(t0);
        m.tick(t0 + s(5));
        assert_eq!(m.tick(t0 + s(15)), Some(TileAction::Close));
        match m.state() {
            TileState::Reconnecting {
                attempt, retry_at, ..
            } => {
                assert_eq!(*attempt, 1);
                assert_eq!(*retry_at, t0 + s(16));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(m.tick(t0 + s(15)), None);
        assert_eq!(m.tick(t0 + s(16)), Some(TileAction::Open));
        assert_eq!(m.state(), &TileState::Connecting { since: t0 + s(16) });
    }

    #[test]
    fn connect_timeout_counts_as_failure() {
        let t0 = Instant::now();
        let mut m = TileMachine::new(TilePolicy::default());
        m.start(t0);
        assert_eq!(m.tick(t0 + s(4)), None);
        assert_eq!(m.tick(t0 + s(5)), Some(TileAction::Close));
        assert!(matches!(
            m.state(),
            TileState::Reconnecting { attempt: 1, .. }
        ));
    }

    #[test]
    fn backoff_doubles_caps_and_goes_offline_but_keeps_retrying() {
        let p = TilePolicy::default();
        let mut t = Instant::now();
        let mut m = TileMachine::new(p);
        m.start(t);
        let mut delays = Vec::new();
        for _ in 0..8 {
            assert_eq!(m.failure(net_err(), t), Some(TileAction::Close));
            let retry_at = match m.state() {
                TileState::Reconnecting { retry_at, .. } | TileState::Offline { retry_at, .. } => {
                    *retry_at
                }
                other => panic!("unexpected {other:?}"),
            };
            delays.push(retry_at - t);
            t = retry_at;
            assert_eq!(m.tick(t), Some(TileAction::Open));
        }
        assert_eq!(
            delays,
            [1, 2, 4, 8, 16, 30, 30, 30].map(s).to_vec(),
            "bounded exponential backoff"
        );
        // Offline from the fifth consecutive failure, still retrying.
        m.failure(net_err(), t);
        assert!(matches!(m.state(), TileState::Offline { .. }));
        assert!(!m.is_live());
    }

    #[test]
    fn camera_returning_resets_backoff() {
        let mut t = Instant::now();
        let mut m = TileMachine::new(TilePolicy::default());
        m.start(t);
        for _ in 0..6 {
            m.failure(net_err(), t);
            t += s(30);
            m.tick(t);
        }
        m.frame(t);
        assert!(m.is_live(), "image resumes when the stream returns");
        m.failure(net_err(), t);
        assert!(matches!(
            m.state(),
            TileState::Reconnecting { attempt: 1, retry_at, .. } if *retry_at == t + s(1)
        ));
    }

    #[test]
    fn auth_errors_are_terminal_until_credentials_change() {
        for err in [
            BackendError::InvalidCredentials,
            BackendError::PermissionDenied("live view".into()),
        ] {
            let t0 = Instant::now();
            let mut m = live_tile(t0);
            assert_eq!(m.failure(err.clone(), t0), Some(TileAction::Close));
            assert_eq!(m.state(), &TileState::Error(err));
            for h in [1, 60, 3600, 86_400] {
                assert_eq!(m.tick(t0 + s(h)), None, "no automatic retry");
            }
            assert_eq!(m.start(t0 + s(1)), None);
            assert_eq!(m.credentials_changed(t0 + s(10)), Some(TileAction::Open));
            assert!(matches!(m.state(), TileState::Connecting { .. }));
        }
    }

    #[test]
    fn stop_closes_and_prevents_reopen() {
        let t0 = Instant::now();
        let mut m = live_tile(t0);
        assert_eq!(m.stop(), Some(TileAction::Close));
        assert_eq!(m.state(), &TileState::Idle);
        assert_eq!(m.tick(t0 + s(100)), None);
        // Stopping while waiting to retry has no session to close.
        let mut m = live_tile(t0);
        m.failure(net_err(), t0);
        assert_eq!(m.stop(), None);
        assert_eq!(m.tick(t0 + s(100)), None);
    }

    #[test]
    fn late_events_from_closed_sessions_are_ignored() {
        let t0 = Instant::now();
        let mut m = live_tile(t0);
        m.failure(net_err(), t0);
        let before = m.state().clone();
        m.frame(t0 + s(1) / 2);
        assert_eq!(m.failure(net_err(), t0), None);
        assert_eq!(m.state(), &before);
    }
}
