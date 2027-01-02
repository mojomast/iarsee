//! A service result never authorizes retiring a retry or changing packages.
//! The host verifies route and delivery evidence over an independent channel.
use super::*;
use ring::digest::{Context, SHA256};

/// Includes the newest receipt, which cannot be pruned.
pub const MAX_RECEIPTS: usize = 4;
/// Never evict a spent MLS reference to make room for a new one.
pub const MAX_RETIRED: usize = 256;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) wire: Envelope,
    pub(super) body: Body,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct History {
    pub(super) revision: u64,
    // Highest ID retired, rotated or abandoned. Never derived from the
    // surviving prefix after pruning.
    pub(super) floor: u64,
    pub(super) retired: Vec<[u8; 32]>,
    // The newest sender ID is always `floor`. Earlier v2 snapshots retained
    // only that ID, so these IDs cover a suffix of the preceding references.
    // Never guess missing IDs: a sender can skip arbitrary sequence numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_ids: Vec<u64>,
    pub(super) records: Vec<Record>,
}

impl History {
    pub(super) fn validate(&self, snapshot: &Snapshot, revision: u64) -> Result<(), Failure> {
        if self.revision != revision || self.floor == 0 || snapshot.route.is_none() {
            return Err(Failure::Invalid);
        }
        let newer = |wire: &Envelope| valid(wire) && wire.id > self.floor;
        if snapshot.local.role == Role::Sender {
            let count = self.retired.len();
            if !self.records.is_empty()
                || !(1..=MAX_RETIRED).contains(&count)
                || self.prior_ids.len() >= count
                || self.prior_ids.first() == Some(&0)
                || self.prior_ids.windows(2).any(|pair| pair[0] >= pair[1])
                || self.prior_ids.last().is_some_and(|id| *id >= self.floor)
                || self
                    .retired
                    .iter()
                    .enumerate()
                    .any(|(i, key)| self.retired[..i].contains(key))
            {
                return Err(Failure::Invalid);
            }
            let ready = 2 + 2 * count as u64;
            return match &snapshot.phase {
                Phase::Ready if revision == ready => Ok(()),
                Phase::Sealed(w) if newer(w) && revision == ready + 1 => {
                    let reference = w.package_reference().map_err(|_| Failure::Invalid)?;
                    if self.retired.contains(&reference) {
                        return Err(Failure::Invalid);
                    }
                    Ok(())
                }
                _ => Err(Failure::Invalid),
            };
        }
        if revision < 4
            || !self.retired.is_empty()
            || !self.prior_ids.is_empty()
            || self.records.len() >= MAX_RECEIPTS
        {
            return Err(Failure::Invalid);
        }
        let mut previous = 0;
        for record in &self.records {
            if !valid(&record.wire)
                || record.wire.id <= previous
                || record.wire.id > self.floor
                || !(1..=4096).contains(&record.body.0.len())
            {
                return Err(Failure::Invalid);
            }
            previous = record.wire.id;
        }
        match &snapshot.phase {
            Phase::Published(bundle) => {
                let package = bundle
                    .public(&snapshot.local.pin)
                    .map_err(|_| Failure::Invalid)?;
                if package.len() > MAX_ITEM_BYTES {
                    return Err(Failure::Full);
                }
                Ok(())
            }
            Phase::Opening(_, w) if revision >= 5 && newer(w) => Ok(()),
            Phase::Accepted(w, body)
                if revision >= 6 && newer(w) && (1..=4096).contains(&body.0.len()) =>
            {
                Ok(())
            }
            _ => Err(Failure::Invalid),
        }
    }
}

impl Snapshot {
    pub(super) fn older(&self) -> &[Record] {
        self.history.as_ref().map_or(&[], |h| h.records.as_slice())
    }

    pub(super) fn latest(&self) -> Option<&Envelope> {
        match &self.phase {
            Phase::Accepted(w, _) => Some(w),
            _ => self.older().last().map(|record| &record.wire),
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Action {
    /// Permanently discard this sender retry, even if submission was uncertain.
    Retire,
    /// Keep the receipt and issue a fresh one-time package.
    Rotate,
    /// Abandon an interrupted opening without delivering or acknowledging it.
    Replace,
}

fn evidence(wire: &Envelope) -> [u8; 32] {
    let mut hash = Context::new(&SHA256);
    hash.update(&wire.id.to_be_bytes());
    hash.update(&(wire.welcome.len() as u64).to_be_bytes());
    hash.update(&wire.welcome);
    hash.update(&wire.message);
    hash.finish().as_ref().try_into().expect("SHA-256 length")
}

#[must_use]
pub struct Transition<'a> {
    endpoint: &'a mut Endpoint,
    action: Action,
    id: u64,
    digest: [u8; 32],
}

impl Transition<'_> {
    pub fn action(&self) -> Action {
        self.action
    }

    pub fn delivery(&self) -> (u64, [u8; 32]) {
        (self.id, self.digest)
    }

    /// Sender's public MLS reference for independently reviewing a withdrawal
    /// when a sealed message never reached the recipient.
    pub fn publication_used(&self) -> Result<(u64, [u8; 32]), Failure> {
        let Phase::Sealed(wire) = &self.endpoint.snapshot.phase else {
            return Err(Failure::Conflict);
        };
        Ok((
            wire.id,
            wire.package_reference().map_err(|_| Failure::Invalid)?,
        ))
    }

    pub fn bindings(&self) -> (&Binding, &Binding, &str) {
        let route = self
            .endpoint
            .snapshot
            .route
            .as_ref()
            .expect("reviewed route");
        (self.endpoint.binding(), &route.peer, &route.service)
    }

    /// Require separate verification of the peer, service, exact delivery and
    /// intended disposition. Queue disappearance alone is insufficient.
    /// After Rotate or Replace, `publish()` exports the committed new package.
    pub fn confirm(
        self,
        peer: &Binding,
        service: &str,
        delivery: (u64, [u8; 32]),
    ) -> Result<(), Failure> {
        if self.delivery() != delivery {
            return Err(Failure::Conflict);
        }
        let (_, expected, card) = self.bindings();
        if expected != peer || card != service {
            return Err(Failure::Route);
        }
        let ep = self.endpoint;
        ep.current()?;
        let next = match &ep.snapshot.phase {
            Phase::Sealed(wire) => {
                let reference = wire.package_reference().map_err(|_| Failure::Invalid)?;
                let history = ep.snapshot.history.get_or_insert_with(History::default);
                if !history.retired.is_empty() {
                    history.prior_ids.push(history.floor);
                }
                history.retired.push(reference);
                Phase::Ready
            }
            Phase::Accepted(..) | Phase::Opening(..) => {
                let fresh = ep.mls.publication().map_err(|_| Failure::NeedsNewSession)?;
                Phase::Published(Box::new(fresh))
            }
            _ => return Err(Failure::Conflict),
        };
        let history = ep.snapshot.history.get_or_insert_with(History::default);
        if let Phase::Accepted(wire, body) = std::mem::replace(&mut ep.snapshot.phase, next) {
            history.records.push(Record { wire, body });
        }
        history.floor = self.id;
        ep.snapshot.version = 2;
        ep.commit()
    }
}

impl Endpoint {
    /// Recover reviewed sender retirements, oldest first, for an independently
    /// verified recipient and service. The last pair survives even on legacy
    /// v2 profiles where earlier IDs were never recorded. Retain known pairs
    /// with the bounded spent list; a later seal is not proof of replacement.
    ///
    /// These public references prove neither delivery nor consent. Separately
    /// verify the selected pair with the recipient before reviewing withdrawal.
    pub fn retired_publications(
        &self,
        peer: &Binding,
        service: &str,
    ) -> Result<Vec<(u64, [u8; 32])>, Failure> {
        let route = self.route(Role::Sender)?;
        if &route.peer != peer || route.service != service {
            return Err(Failure::Route);
        }
        let Some(history) = &self.snapshot.history else {
            return Ok(Vec::new());
        };
        let start = history.retired.len() - history.prior_ids.len() - 1;
        Ok(history
            .prior_ids
            .iter()
            .copied()
            .chain(std::iter::once(history.floor))
            .zip(history.retired[start..].iter().copied())
            .collect())
    }

    /// A review holds the endpoint exclusively. Dropping it cancels the action.
    pub fn review_transition(&mut self, action: Action) -> Result<Transition<'_>, Failure> {
        self.current()?;
        let wire = match (action, &self.snapshot.phase) {
            (Action::Retire, Phase::Sealed(wire)) => {
                if self
                    .snapshot
                    .history
                    .as_ref()
                    .is_some_and(|h| h.retired.len() >= MAX_RETIRED)
                {
                    return Err(Failure::Full);
                }
                wire
            }
            (Action::Rotate, Phase::Accepted(wire, _)) => {
                if self.snapshot.older().len() + 1 >= MAX_RECEIPTS {
                    return Err(Failure::Full);
                }
                wire
            }
            (Action::Replace, Phase::Opening(_, wire)) => wire,
            _ => return Err(Failure::Conflict),
        };
        if wire.id == u64::MAX && action != Action::Retire {
            return Err(Failure::Full);
        }
        let id = wire.id;
        let digest = evidence(wire);
        Ok(Transition {
            endpoint: self,
            action,
            id,
            digest,
        })
    }

    /// Includes the in-flight ID, if any. A lower or equal ID can never
    /// start another delivery, even when the corresponding body is removed.
    pub fn replay_floor(&self) -> Result<u64, Failure> {
        self.current()?;
        Ok(match &self.snapshot.phase {
            Phase::Accepted(w, _) | Phase::Opening(_, w) | Phase::Sealed(w) => w.id,
            _ => self.snapshot.history.as_ref().map_or(0, |h| h.floor),
        })
    }

    pub fn receipt_ids(&self) -> Result<Vec<u64>, Failure> {
        self.route(Role::Recipient)?;
        let mut ids: Vec<_> = self.snapshot.older().iter().map(|r| r.wire.id).collect();
        if let Phase::Accepted(w, _) = &self.snapshot.phase {
            ids.push(w.id);
        }
        Ok(ids)
    }

    /// Only for a sender-confirmed sealed delivery that never arrived.
    /// Obtain `used` from the sender's review or `retired_publications`, independently of
    /// any service status. An interrupted Opening cannot use this path.
    pub fn review_withdrawal(&mut self, used: (u64, [u8; 32])) -> Result<Withdrawal<'_>, Failure> {
        self.route(Role::Recipient)?;
        let Phase::Published(bundle) = &self.snapshot.phase else {
            return Err(Failure::Conflict);
        };
        if used.0 <= self.replay_floor()?
            || used.0 == u64::MAX
            || bundle.reference().map_err(|_| Failure::Invalid)? != used.1
        {
            return Err(Failure::Conflict);
        }
        Ok(Withdrawal {
            endpoint: self,
            used,
        })
    }

    /// Review an oldest prefix only. The latest exact ACK evidence survives
    /// even after publication of the next package.
    pub fn review_prune(&mut self, count: usize) -> Result<PruneReview<'_>, Failure> {
        let len = self.receipt_ids()?.len();
        if matches!(self.snapshot.phase, Phase::Opening(..)) {
            return Err(Failure::NeedsNewSession);
        }
        if count == 0 || count >= len {
            return Err(Failure::Invalid);
        }
        Ok(PruneReview {
            endpoint: self,
            count,
        })
    }
}

#[must_use]
pub struct Withdrawal<'a> {
    endpoint: &'a mut Endpoint,
    used: (u64, [u8; 32]),
}

impl Withdrawal<'_> {
    pub fn publication_used(&self) -> (u64, [u8; 32]) {
        self.used
    }

    /// Permanently drop the matching unused private bundle. This neither
    /// fabricates a receipt nor acknowledges an unseen delivery.
    pub fn confirm(self, peer: &Binding, service: &str) -> Result<(), Failure> {
        let ep = self.endpoint;
        let route = ep.route(Role::Recipient)?;
        if &route.peer != peer || route.service != service {
            return Err(Failure::Route);
        }
        let fresh = ep.mls.publication().map_err(|_| Failure::NeedsNewSession)?;
        ep.snapshot
            .history
            .get_or_insert_with(History::default)
            .floor = self.used.0;
        ep.snapshot.version = 2;
        ep.advance(Phase::Published(Box::new(fresh)))
    }
}

#[must_use]
pub struct PruneReview<'a> {
    endpoint: &'a mut Endpoint,
    count: usize,
}

impl PruneReview<'_> {
    /// Private display only. Nothing is written until explicit confirmation.
    pub fn selected(&self) -> impl ExactSizeIterator<Item = (u64, &[u8])> {
        self.endpoint.snapshot.older()[..self.count]
            .iter()
            .map(|r| (r.wire.id, r.body.0.as_slice()))
    }

    pub fn confirm(self, peer: &Binding, service: &str) -> Result<(), Failure> {
        let ep = self.endpoint;
        let route = ep.route(Role::Recipient)?;
        if &route.peer != peer || route.service != service {
            return Err(Failure::Route);
        }
        let history = ep.snapshot.history.as_mut().ok_or(Failure::Conflict)?;
        history.records.drain(..self.count);
        ep.commit()
    }
}
