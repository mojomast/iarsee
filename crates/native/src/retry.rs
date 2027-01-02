//! Manual re-pairing retains the prior binding, attempt budget and at most
//! one inactive Studio history. A retry never restores grants.
//! Neither review nor observing an interruption starts a worker.
use super::{
    EndReason, Pairing, Service, SessionBinding, Start, display_invite, display_pin,
    invitation_digest,
};
use iarsee_direct::{
    fingerprint, inspect,
    reconnect::{Error, Limits, Policy, PrivacyMode},
};
use std::time::Duration;
use tokio::time::Instant;

// All starts are explicit, so permit an immediate correction with a fresh
// invitation. Hosting and joining share one budget, including cancellations.
const LIMITS: Limits = Limits {
    max_attempts: 5,
    initial_backoff: Duration::ZERO,
    max_backoff: Duration::ZERO,
    deadline: Duration::from_secs(600),
};
const MISSING: &str = "There is no interrupted room to retry.";
const EXPIRED: &str = "The retry window has ended. Pair again to start a new room.";
const WRONG_PAIR: &str = "Use the same two devices as the interrupted room.";
const REUSED: &str = "Request a fresh invitation for each retry.";

pub(super) struct Interrupted {
    pub(super) studio: Option<std::sync::Arc<std::sync::OnceLock<super::studio::Recovery>>>,
    binding: SessionBinding,
    // Direct's policy is directional: it governs dials to the original peer.
    // Hosts bind a new listener and generate their own invitation each time.
    guest: Policy,
    attempts: u32,
    joining: bool,
    // Review is read-only; Policy checks the underlying nonce on begin.
    used: Vec<[u8; 32]>,
}

impl Interrupted {
    pub(super) fn new(binding: SessionBinding) -> Option<Self> {
        let guest = Policy::new(
            PrivacyMode::DirectLocal,
            binding.peer_pin,
            binding.local_pin,
            LIMITS,
        )
        .ok()?;
        Some(Self {
            studio: None,
            binding,
            guest,
            attempts: 0,
            joining: false,
            used: vec![binding.room],
        })
    }

    fn remaining_at(&self, now: Instant) -> u32 {
        if now >= self.guest.deadline().into() {
            return 0;
        }
        LIMITS.max_attempts.saturating_sub(self.attempts)
    }

    fn check(&self, local: Option<[u8; 32]>, peer: [u8; 32]) -> Result<(), String> {
        if local != Some(self.binding.local_pin) || peer != self.binding.peer_pin {
            return Err(WRONG_PAIR.into());
        }
        if self.remaining_at(Instant::now()) == 0 {
            return Err(EXPIRED.into());
        }
        Ok(())
    }

    fn fresh(&self, invite: &str) -> Result<[u8; 32], String> {
        let digest = invitation_digest(invite);
        if self.used.contains(&digest) {
            return Err(REUSED.into());
        }
        Ok(digest)
    }

    pub(super) fn finish(&mut self, connected: bool) {
        if self.joining {
            // The worker enforced the cutoff; polling may happen later.
            let _ = if connected {
                self.guest.succeeded()
            } else {
                self.guest.failed()
            };
            self.joining = false;
        }
    }
}

impl Service {
    /// Set by polling an authenticated interruption. Remains available during
    /// a retry and after failed or cancelled attempts, even if time runs out.
    pub fn interrupted_binding(&self) -> Option<SessionBinding> {
        self.interrupted.as_ref().map(|prior| prior.binding)
    }

    /// Remaining manual starts, independent of an attempt already in progress.
    /// Reviews and starts recheck the deadline even if the UI is stale.
    pub fn retry_attempts_left(&self) -> u32 {
        self.interrupted
            .as_ref()
            .map_or(0, |prior| prior.remaining_at(Instant::now()))
    }

    /// Check the proposed guest locally, without consuming an attempt.
    pub fn review_retry_card(&self, card: &str) -> Result<String, String> {
        let prior = self.interrupted.as_ref().ok_or(MISSING)?;
        let peer = fingerprint(card).map_err(|e| e.to_string())?;
        prior.check(self.device_pin(), peer)?;
        Ok(display_pin(peer))
    }

    /// Check both roles and the invitation locally, without dialing.
    pub fn review_retry_invite(&self, invite: &str) -> Result<String, String> {
        let prior = self.interrupted.as_ref().ok_or(MISSING)?;
        let (address, host, guest) = inspect(invite).map_err(|e| e.to_string())?;
        prior.check(self.device_pin(), host)?;
        if guest != prior.binding.local_pin {
            return Err(WRONG_PAIR.into());
        }
        prior.fresh(invite)?;
        Ok(display_invite(address, host))
    }

    /// Host a fresh room for the interrupted pair, regardless of prior roles.
    /// At most five starts across both roles within ten minutes of interruption.
    pub fn retry_host(&mut self, name: &str, ip: &str, card: &str) -> Result<(), String> {
        self.start_host(name, ip, card, Pairing::Retry)
    }

    /// Consume a fresh invitation and dial once. Shares [`Self::retry_host`]'s
    /// limits. Both peers must explicitly retry the same interrupted room.
    pub fn retry_join(&mut self, name: &str, invite: &str) -> Result<(), String> {
        self.start_guest(name, invite, Pairing::Retry)
    }

    pub(super) fn begin_retry(&mut self, peer: [u8; 32], start: &Start) -> Result<Attempt, String> {
        let local = self.device_pin();
        let prior = self.interrupted.as_mut().ok_or(MISSING)?;
        prior.check(local, peer)?;
        if let Start::Join(invite) = start {
            let digest = prior.fresh(invite)?;
            prior.guest.begin(invite).map_err(|e| match e {
                Error::Deadline | Error::Exhausted => EXPIRED,
                Error::PeerChanged => WRONG_PAIR,
                _ => REUSED,
            })?;
            prior.used.push(digest);
            prior.joining = true;
        }
        prior.attempts += 1;
        Ok(Attempt {
            studio: prior.studio.clone(),
            prior: prior.binding,
            deadline: prior.guest.deadline().into(),
        })
    }

    /// Abort only pending retry setup. [`Self::leave`] also forgets the pair.
    pub fn cancel_retry(&mut self) {
        if let Some(prior) = &mut self.interrupted {
            self.session = None;
            prior.finish(false);
        }
    }
}

pub(super) struct Attempt {
    pub(super) studio: Option<std::sync::Arc<std::sync::OnceLock<super::studio::Recovery>>>,
    prior: SessionBinding,
    pub(super) deadline: Instant,
}

pub(super) fn expired() -> EndReason {
    EndReason::Setup(EXPIRED.into())
}

impl Attempt {
    pub(super) fn check_deadline(&self) -> Result<(), EndReason> {
        if Instant::now() >= self.deadline {
            return Err(expired());
        }
        Ok(())
    }

    pub(super) fn check_host_invite(&self, invite: &str) -> Result<(), EndReason> {
        let (_, host, guest) = inspect(invite)?;
        if host != self.prior.local_pin || guest != self.prior.peer_pin {
            return Err(EndReason::Setup(WRONG_PAIR.into()));
        }
        if self.prior.room == invitation_digest(invite) {
            return Err(EndReason::Setup(REUSED.into()));
        }
        Ok(())
    }

    pub(super) fn extend_hello(&self, hello: &mut Vec<u8>) {
        // Immediately after the new RoomId, NUL is invalid in every ordinary
        // display name. Both TLS peers require the entire prefix before a name.
        hello.extend_from_slice(b"\0retry-v1\0");
        hello.extend_from_slice(&self.prior.room);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;
    use tokio::{runtime::Handle, time::timeout};

    async fn next(service: &mut Service) -> Event {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(event) = service.poll() {
                    return event;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("missing room event")
    }

    async fn invitation(host: &mut Service) -> String {
        let Event::Invitation(invite) = next(host).await else {
            panic!("missing invitation");
        };
        invite
    }

    async fn interrupted_pair() -> (Service, Service) {
        let rt = Handle::current();
        let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
        a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
        b.join("b", &invitation(&mut a).await).unwrap();
        for s in [&mut a, &mut b] {
            assert!(matches!(next(s).await, Event::Connected(_)));
        }
        // Terminate the worker without sending Leave.
        a.session.as_ref().unwrap().task.abort();
        for s in [&mut a, &mut b] {
            let original = s.session_binding().unwrap();
            assert!(s.interrupted_binding().is_none());
            assert!(matches!(
                next(s).await,
                Event::Ended(EndReason::Interrupted)
            ));
            assert!(s.interrupted_binding() == Some(original));
        }
        (a, b)
    }

    #[tokio::test]
    async fn both_peers_require_the_last_digest_byte_before_connecting() {
        let (mut a, mut b) = interrupted_pair().await;
        let card = a.card().unwrap();
        let original = a.interrupted_binding().unwrap();
        b.interrupted.as_mut().unwrap().binding.room[31] ^= 1;
        b.retry_host("b", "127.0.0.1", &card).unwrap();
        let rejected = invitation(&mut b).await;
        a.retry_join("a", &rejected).unwrap();
        for s in [&mut a, &mut b] {
            assert!(matches!(next(s).await, Event::Ended(EndReason::Protocol)));
            assert!(s.session_binding().is_none());
        }
        assert!(a.retry_join("a", &rejected).is_err());
        b.interrupted.as_mut().unwrap().binding.room[31] ^= 1;
        b.retry_host("b", "127.0.0.1", &card).unwrap();
        a.retry_join("a", &invitation(&mut b).await).unwrap();
        for s in [&mut a, &mut b] {
            assert!(matches!(next(s).await, Event::Connected(_)));
            assert!(s.interrupted_binding().is_none());
            assert_ne!(s.session_binding().unwrap().room, original.room);
        }
    }

    #[tokio::test]
    async fn ordinary_join_cannot_complete_a_retry_on_either_side() {
        let (mut a, mut b) = interrupted_pair().await;
        let original = a.interrupted_binding();
        a.retry_host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
        b.join("b", &invitation(&mut a).await).unwrap();
        for s in [&mut a, &mut b] {
            assert!(matches!(next(s).await, Event::Ended(_)));
            assert!(s.session_binding().is_none());
        }
        assert!(a.interrupted_binding() == original);
        assert!(b.interrupted_binding().is_none());
    }

    #[tokio::test]
    async fn cancellation_consumes_invitation_and_shared_budget_before_worker_runs() {
        let (mut a, mut b) = interrupted_pair().await;
        assert_eq!(a.retry_attempts_left(), LIMITS.max_attempts);
        let interrupted = a.interrupted.as_ref().unwrap();
        assert_eq!(
            interrupted.remaining_at(interrupted.guest.deadline().into()),
            0
        );
        let card = b.card().unwrap();
        b.retry_host("b", "127.0.0.1", &a.card().unwrap()).unwrap();
        let invite = invitation(&mut b).await;
        a.retry_join("a", &invite).unwrap();
        a.cancel_retry();
        assert_eq!(a.retry_attempts_left(), LIMITS.max_attempts - 1);
        assert!(a.review_retry_invite(&invite).is_err());
        assert!(a.retry_join("a", &invite).is_err());
        for _ in 1..LIMITS.max_attempts {
            a.retry_host("a", "127.0.0.1", &card).unwrap();
            a.cancel_retry();
        }
        assert_eq!(a.retry_attempts_left(), 0);
        assert!(a.retry_host("a", "127.0.0.1", &card).is_err());
        assert!(a.interrupted_binding().is_some());
        a.leave();
        assert!(a.interrupted_binding().is_none());
    }
}
