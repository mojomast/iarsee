//! Experimental restart boundary for membership policy only. The host owns
//! authentication, freshness, protected storage and single-writer exclusion.
//! Keep the authority observation stable through installation and continue
//! the monotonic policy clock. A restored policy cannot resume an MLS ratchet
//! or clear an interrupted send/receive. Recheck authority before dispatch.

use crate::membership::{Error, Head, MAX_CHECKPOINT_BYTES, Membership, Pin, Role, Roster};
use std::num::NonZeroU64;

/// One coherent host observation for the requested group and local device.
/// The protected record can advance without changing the policy revision
/// (for example, when recording the clock). Both must match independently.
pub struct Current<'a> {
    pub head: &'a Head,
    pub approved: &'a [(Pin, Role)],
    pub local: &'a Pin,
    pub record_revision: NonZeroU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unconfirmed {
    Unavailable,
    Stale,
    Conflicting,
    Removed,
}

/// Supply independently authenticated, current facts or refuse. Never use
/// the reopened record, a cached status or the request itself as evidence.
/// The host must bind the record revision to the exact protected record in
/// this group/device's store lineage and reject forks or uncertain freshness.
/// This interface cannot detect rollback of the authority itself.
pub trait Authority {
    fn current(&mut self, group: &[u8], local: &Pin) -> Result<Current<'_>, Unconfirmed>;
}

/// One independent review binds the policy facts to the exact confidential
/// checkpoint plaintext. Keep the borrowed bytes protected and out of logs.
pub struct ReviewedRecord<'a> {
    pub current: Current<'a>,
    pub exact: &'a [u8],
}

/// Same host obligations as [`Authority`]. Return both parts together so a
/// second lookup cannot mix observations. Never source `exact` from the
/// candidate read. Refuse if the independently retained review is uncertain.
pub trait ReviewedAuthority {
    fn reviewed(&mut self, group: &[u8], local: &Pin) -> Result<ReviewedRecord<'_>, Unconfirmed>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Authority(Unconfirmed),
    RecordMismatch,
    Policy(Error),
}

/// `group` and `local` identify the intended session independently of disk.
/// `active` must come from a clean, active, verified MLS group. `record` is
/// the revision and confidential plaintext from one authenticated store read.
/// Do not retry a refusal with an older record or bootstrap fresh policy.
pub fn reconcile(
    authority: &mut (impl Authority + ?Sized),
    group: &[u8],
    local: &Pin,
    active: Roster,
    record: (u64, &[u8]),
) -> Result<Membership, Refusal> {
    let facts = authority
        .current(group, local)
        .map_err(Refusal::Authority)?;
    restore(facts, group, local, active, record)
}

/// Apply [`reconcile`]'s checks and require the same authenticated read to
/// match the host's exact review. Equal revisions and heads can still hide
/// divergent policy clocks. Never fall back to `reconcile` after refusal.
pub fn reconcile_reviewed(
    authority: &mut (impl ReviewedAuthority + ?Sized),
    group: &[u8],
    local: &Pin,
    active: Roster,
    record: (u64, &[u8]),
) -> Result<Membership, Refusal> {
    let review = authority
        .reviewed(group, local)
        .map_err(Refusal::Authority)?;
    let (_, bytes) = record;
    if bytes.len() > MAX_CHECKPOINT_BYTES || review.exact.len() > MAX_CHECKPOINT_BYTES {
        return Err(Refusal::Policy(Error::Capacity));
    }
    if review.exact != bytes {
        return Err(Refusal::RecordMismatch);
    }
    restore(review.current, group, local, active, record)
}

fn restore(
    facts: Current<'_>,
    group: &[u8],
    local: &Pin,
    active: Roster,
    record: (u64, &[u8]),
) -> Result<Membership, Refusal> {
    if facts.head.group_id() != group {
        return Err(Refusal::Policy(Error::WrongGroup));
    }
    if facts.local != local {
        return Err(Refusal::Policy(Error::WrongDevice));
    }
    let (revision, bytes) = record;
    if revision != facts.record_revision.get() {
        return Err(Refusal::RecordMismatch);
    }
    let policy = Membership::restore_checkpoint(bytes, active, facts.approved, facts.head)
        .map_err(Refusal::Policy)?;
    if policy.role(local).is_none() {
        return Err(Refusal::Policy(Error::NotMember));
    }
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::membership::VERSION;
    use Role::{Admin, Member};

    fn pin(id: u8) -> Pin {
        Pin::new(&[id], &[id; 32]).unwrap()
    }

    fn roster(authenticator: u8) -> Roster {
        Roster::new(b"room", 7, &[authenticator; 32], [pin(1), pin(2)]).unwrap()
    }

    // The fixture's independent decision is a same-epoch demotion at
    // policy revision 1, stored at record revision 9.
    struct Host {
        head: Head,
        roles: Vec<(Pin, Role)>,
        local: Pin,
        refusal: Option<Unconfirmed>,
    }

    impl Host {
        fn confirmed() -> Self {
            Self {
                head: Head::from_roster(&roster(5), 1),
                roles: vec![(pin(2), Member), (pin(1), Admin)],
                local: pin(2),
                refusal: None,
            }
        }
    }

    impl Authority for Host {
        fn current(&mut self, _: &[u8], _: &Pin) -> Result<Current<'_>, Unconfirmed> {
            if let Some(reason) = self.refusal {
                return Err(reason);
            }
            Ok(Current {
                head: &self.head,
                approved: &self.roles,
                local: &self.local,
                record_revision: NonZeroU64::new(9).unwrap(),
            })
        }
    }

    fn checkpoint() -> Vec<u8> {
        let mut policy =
            Membership::new(VERSION, roster(5), &[(pin(1), Admin), (pin(2), Admin)]).unwrap();
        policy
            .set_role(&policy.head(), &pin(1), &pin(2), Member)
            .unwrap();
        policy.encode_checkpoint(&roster(5)).unwrap()
    }

    fn reopen(host: &mut Host, record: (u64, &[u8])) -> Result<Membership, Refusal> {
        reconcile(host, b"room", &pin(2), roster(5), record)
    }

    #[test]
    fn restores_exact_demotion_and_history() {
        let mut host = Host::confirmed();
        let policy = reopen(&mut host, (9, &checkpoint())).unwrap();
        assert!(policy.head() == host.head);
        assert_eq!(policy.role(&pin(2)), Some(Member));
        assert_eq!(policy.history().len(), 1);
        assert_eq!(policy.history()[0].previous_role, Some(Admin));
    }

    #[test]
    fn no_local_fallback_after_authority_refusal() {
        let bytes = checkpoint();
        let mut host = Host::confirmed();
        for reason in [
            Unconfirmed::Unavailable,
            Unconfirmed::Stale,
            Unconfirmed::Conflicting,
            Unconfirmed::Removed,
        ] {
            host.refusal = Some(reason);
            assert_eq!(
                reopen(&mut host, (9, &bytes)).err(),
                Some(Refusal::Authority(reason))
            );
        }
    }

    #[test]
    fn neither_revision_can_substitute_for_the_other() {
        let bytes = checkpoint();
        let mut host = Host::confirmed();
        for revision in [0, 1, 8, 10] {
            assert_eq!(
                reopen(&mut host, (revision, &bytes)).err(),
                Some(Refusal::RecordMismatch)
            );
        }
        for revision in [0, 2] {
            host.head = Head::from_roster(&roster(5), revision);
            assert_eq!(
                reopen(&mut host, (9, &bytes)).err(),
                Some(Refusal::Policy(Error::StaleHead))
            );
        }
    }

    #[test]
    fn rejects_conflicting_roles_pins_and_incomplete_approval() {
        let bytes = checkpoint();
        for roles in [
            vec![(pin(1), Admin), (pin(2), Admin)],
            vec![(pin(1), Admin), (pin(3), Member)],
            vec![(pin(1), Admin)],
        ] {
            let mut host = Host {
                roles,
                ..Host::confirmed()
            };
            assert_eq!(
                reopen(&mut host, (9, &bytes)).err(),
                Some(Refusal::Policy(Error::WrongRoster))
            );
        }
    }

    #[test]
    fn rejects_forked_epoch_wrong_scope_and_removed_local_device() {
        let bytes = checkpoint();
        let record = (9, bytes.as_slice());
        let mut host = Host::confirmed();
        assert_eq!(
            reconcile(&mut host, b"room", &pin(2), roster(6), record).err(),
            Some(Refusal::Policy(Error::WrongEpoch))
        );
        assert_eq!(
            reconcile(&mut host, b"other", &pin(2), roster(5), record).err(),
            Some(Refusal::Policy(Error::WrongGroup))
        );
        host.local = pin(3);
        assert_eq!(
            reopen(&mut host, record).err(),
            Some(Refusal::Policy(Error::WrongDevice))
        );
        assert_eq!(
            reconcile(&mut host, b"room", &pin(3), roster(5), record).err(),
            Some(Refusal::Policy(Error::NotMember))
        );
    }

    #[test]
    fn no_version_downgrade_or_bootstrap_on_missing_bytes() {
        let mut host = Host::confirmed();
        assert_eq!(
            reopen(&mut host, (9, &[])).err(),
            Some(Refusal::Policy(Error::InvalidCheckpoint))
        );
        host.head.version = 0;
        assert_eq!(
            reopen(&mut host, (9, &checkpoint())).err(),
            Some(Refusal::Policy(Error::UnsupportedVersion))
        );
    }
}
