//! Opt-in, in-memory retry policy. This module never opens or closes a socket,
//! sleeps, exchanges invitations, or retries on its own. A caller must acquire
//! and authenticate a fresh invitation for each attempt, call [`Policy::begin`]
//! immediately before dialing, and report its outcome. Do not bypass this
//! policy when it is intended to govern a connection. Nonce history is scoped
//! to the policy instance and is lost when it is dropped; it is not a durable
//! replay database. The caller must enforce the deadline on its own futures.
//!
//! # Direct versus Tailcat
//!
//! Direct supports manually exchanged, mutually authenticated TLS over private,
//! link-local or loopback IPv4. It has no discovery, NAT traversal or relay.
//! This policy offers no other transport. The application's existing Tailcat
//! Contacts implementation is separate: its documented configuration uses an
//! encrypted stream through a fixed DERP relay, exposing connection metadata to
//! the relay; relay availability is not guaranteed. This module neither enables
//! nor verifies Tailcat connectivity.

use std::{
    fmt,
    time::{Duration, Instant},
};

const MAX_ATTEMPTS: u32 = 32;

/// Only direct local IPv4 is implemented by this crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyMode {
    DirectLocal,
    Tailcat,
    Other,
}

/// Bounds are per policy instance, including the first attempt.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_attempts: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub deadline: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    InvalidLimits,
    Cancelled,
    Deadline,
    Exhausted,
    InFlight,
    NotInFlight,
    Completed,
    Backoff,
    InvalidInvitation,
    PeerChanged,
    InvitationReused,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// A policy is tied to one exact host/guest identity pair. The caller must
/// independently authenticate these pins, not merely trust an invitation.
pub struct Policy {
    limits: Limits,
    host: [u8; 32],
    guest: [u8; 32],
    deadline: Instant,
    next_allowed: Instant,
    attempts: u32,
    used_nonces: Vec<[u8; 32]>,
    in_flight: bool,
    cancelled: bool,
    completed: bool,
}

impl Policy {
    pub fn new(
        mode: PrivacyMode,
        host: [u8; 32],
        guest: [u8; 32],
        limits: Limits,
    ) -> Result<Self, Error> {
        if mode != PrivacyMode::DirectLocal {
            return Err(Error::Unavailable);
        }
        if limits.max_attempts == 0
            || limits.max_attempts > MAX_ATTEMPTS
            || limits.deadline.is_zero()
            || limits.initial_backoff > limits.max_backoff
            || host == guest
        {
            return Err(Error::InvalidLimits);
        }
        let now = Instant::now();
        let deadline = now
            .checked_add(limits.deadline)
            .ok_or(Error::InvalidLimits)?;
        Ok(Self {
            limits,
            host,
            guest,
            deadline,
            next_allowed: now,
            attempts: 0,
            used_nonces: Vec::new(),
            in_flight: false,
            cancelled: false,
            completed: false,
        })
    }

    /// Authorize exactly one caller-driven attempt. An invitation is consumed
    /// as soon as this succeeds, even if the caller never makes a connection.
    pub fn begin(&mut self, invitation: &str) -> Result<(), Error> {
        self.begin_at(invitation, Instant::now())
    }

    /// Monotonic cutoff for the caller to apply to its in-flight operation.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Earliest time at which the policy will permit another attempt, subject
    /// to all other checks.
    pub fn next_allowed(&self) -> Instant {
        self.next_allowed
    }

    fn begin_at(&mut self, invitation: &str, now: Instant) -> Result<(), Error> {
        self.check_live(now)?;
        if self.in_flight {
            return Err(Error::InFlight);
        }
        if self.attempts >= self.limits.max_attempts {
            return Err(Error::Exhausted);
        }
        if now < self.next_allowed {
            return Err(Error::Backoff);
        }
        let (invite, cert) = super::decode(invitation).map_err(|_| Error::InvalidInvitation)?;
        if super::digest(&cert) != self.host || invite.guest != self.guest {
            return Err(Error::PeerChanged);
        }
        if self.used_nonces.contains(&invite.nonce) {
            return Err(Error::InvitationReused);
        }
        self.used_nonces.push(invite.nonce);
        self.attempts += 1;
        self.in_flight = true;
        Ok(())
    }

    /// Mark a failed attempt and start bounded exponential backoff.
    pub fn failed(&mut self) -> Result<(), Error> {
        self.failed_at(Instant::now())
    }

    fn failed_at(&mut self, now: Instant) -> Result<(), Error> {
        self.check_live(now)?;
        if !self.in_flight {
            return Err(Error::NotInFlight);
        }
        self.in_flight = false;
        let multiplier = 1u32.checked_shl(self.attempts - 1).unwrap_or(u32::MAX);
        let delay = self
            .limits
            .initial_backoff
            .saturating_mul(multiplier)
            .min(self.limits.max_backoff);
        self.next_allowed = now.checked_add(delay).unwrap_or(self.deadline);
        Ok(())
    }

    /// Mark a successful attempt; this policy cannot be reused afterwards.
    pub fn succeeded(&mut self) -> Result<(), Error> {
        self.check_live(Instant::now())?;
        if !self.in_flight {
            return Err(Error::NotInFlight);
        }
        self.in_flight = false;
        self.completed = true;
        Ok(())
    }

    /// Prevent further attempts. The caller must independently cancel any
    /// in-flight future or close any socket it owns.
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    fn check_live(&self, now: Instant) -> Result<(), Error> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else if self.completed {
            Err(Error::Completed)
        } else if now >= self.deadline {
            Err(Error::Deadline)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Device, Host};
    use std::net::Ipv4Addr;

    fn limits() -> Limits {
        Limits {
            max_attempts: 3,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(2),
            deadline: Duration::from_secs(30),
        }
    }

    #[tokio::test]
    async fn retries_require_fresh_invites_exact_pins_and_backoff() {
        let host = Device::generate().unwrap();
        let guest = Device::generate().unwrap();
        let stranger = Device::generate().unwrap();
        let listener = Host::bind(&host, Ipv4Addr::LOCALHOST, &guest.card())
            .await
            .unwrap();
        let invite = listener.invitation();
        let other = Host::bind(&host, Ipv4Addr::LOCALHOST, &stranger.card())
            .await
            .unwrap();
        let wrong_host = Host::bind(&stranger, Ipv4Addr::LOCALHOST, &guest.card())
            .await
            .unwrap();
        let mut p = Policy::new(
            PrivacyMode::DirectLocal,
            host.fingerprint(),
            guest.fingerprint(),
            limits(),
        )
        .unwrap();
        let now = Instant::now();
        assert_eq!(
            p.begin_at(&other.invitation(), now),
            Err(Error::PeerChanged)
        );
        assert_eq!(
            p.begin_at(&wrong_host.invitation(), now),
            Err(Error::PeerChanged)
        );
        assert_eq!(p.begin_at("invalid", now), Err(Error::InvalidInvitation));
        p.begin_at(&invite, now).unwrap();
        assert_eq!(p.begin_at(&invite, now), Err(Error::InFlight));
        p.failed_at(now).unwrap();
        assert_eq!(p.begin_at(&invite, now), Err(Error::Backoff));
        let later = now + Duration::from_secs(1);
        assert_eq!(p.begin_at(&invite, later), Err(Error::InvitationReused));
        let next = Host::bind(&host, Ipv4Addr::LOCALHOST, &guest.card())
            .await
            .unwrap();
        p.begin_at(&next.invitation(), later).unwrap();
        p.failed_at(later).unwrap();
        let third = Host::bind(&host, Ipv4Addr::LOCALHOST, &guest.card())
            .await
            .unwrap();
        assert_eq!(
            p.begin_at(&third.invitation(), later + Duration::from_secs(1)),
            Err(Error::Backoff)
        );
        let third_time = later + Duration::from_secs(2);
        p.begin_at(&third.invitation(), third_time).unwrap();
        p.failed_at(third_time).unwrap();
        assert_eq!(
            p.begin_at(&invite, third_time + Duration::from_secs(2)),
            Err(Error::Exhausted)
        );
    }

    #[tokio::test]
    async fn cancellation_deadline_and_success_are_terminal() {
        let host = Device::generate().unwrap();
        let guest = Device::generate().unwrap();
        let listener = Host::bind(&host, Ipv4Addr::LOCALHOST, &guest.card())
            .await
            .unwrap();
        let invite = listener.invitation();
        let new_policy = || {
            Policy::new(
                PrivacyMode::DirectLocal,
                host.fingerprint(),
                guest.fingerprint(),
                limits(),
            )
            .unwrap()
        };
        let mut cancelled = new_policy();
        cancelled.begin(&invite).unwrap();
        cancelled.cancel();
        assert_eq!(cancelled.failed(), Err(Error::Cancelled));
        assert_eq!(cancelled.begin(&invite), Err(Error::Cancelled));
        let mut expired = new_policy();
        assert_eq!(
            expired.begin_at(&invite, expired.deadline),
            Err(Error::Deadline)
        );
        let mut done = new_policy();
        assert_eq!(done.succeeded(), Err(Error::NotInFlight));
        done.begin(&invite).unwrap();
        done.succeeded().unwrap();
        assert_eq!(done.begin(&invite), Err(Error::Completed));
    }

    #[test]
    fn privacy_and_limits_are_explicit() {
        let pins = ([1; 32], [2; 32]);
        assert!(matches!(
            Policy::new(PrivacyMode::Tailcat, pins.0, pins.1, limits()),
            Err(Error::Unavailable)
        ));
        assert!(matches!(
            Policy::new(PrivacyMode::Other, pins.0, pins.1, limits()),
            Err(Error::Unavailable)
        ));
        let mut invalid = limits();
        invalid.max_attempts = MAX_ATTEMPTS + 1;
        assert!(matches!(
            Policy::new(PrivacyMode::DirectLocal, pins.0, pins.1, invalid),
            Err(Error::InvalidLimits)
        ));
    }
}
