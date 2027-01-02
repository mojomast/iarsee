//! Private, versioned representation for a trusted host. In particular,
//! neither Head nor Membership can be deserialized directly by a caller.

use super::*;
use serde::{Deserialize, Serialize};

const FORMAT: u16 = 1;
/// Up to 64 members and 128 actor/subject pairs, including 255-byte
/// identities rendered as decimal byte arrays, plus the head and metadata.
pub const MAX_CHECKPOINT_BYTES: usize = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    format: u16,
    policy_version: u16,
    epoch: Epoch,
    revision: u64,
    clock: u64,
    members: Vec<(StoredPin, Role)>,
    history: Vec<StoredEvent>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredPin {
    identity: Vec<u8>,
    key: [u8; 32],
}

impl From<&Pin> for StoredPin {
    fn from(pin: &Pin) -> Self {
        Self {
            identity: pin.identity.clone(),
            key: pin.key,
        }
    }
}

impl StoredPin {
    fn pin(&self) -> Result<Pin, Error> {
        Pin::new(&self.identity, &self.key)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredEvent {
    epoch: u64,
    revision: u64,
    actor: StoredPin,
    subject: StoredPin,
    action: Action,
    previous_role: Option<Role>,
}

impl From<&Event> for StoredEvent {
    fn from(event: &Event) -> Self {
        Self {
            epoch: event.epoch,
            revision: event.revision,
            actor: (&event.actor).into(),
            subject: (&event.subject).into(),
            action: event.action,
            previous_role: event.previous_role,
        }
    }
}

impl StoredEvent {
    fn event(&self) -> Result<Event, Error> {
        Ok(Event {
            epoch: self.epoch,
            revision: self.revision,
            actor: self.actor.pin()?,
            subject: self.subject.pin()?,
            action: self.action,
            previous_role: self.previous_role,
        })
    }
}

impl Head {
    /// Reconstruct the expected head from an independently authenticated
    /// observation and policy revision when no live `Head` was retained.
    pub fn from_roster(roster: &Roster, revision: u64) -> Self {
        Self {
            version: VERSION,
            epoch: roster.epoch.clone(),
            revision,
        }
    }
}

impl Membership {
    /// Encode local policy at a clean boundary with a matching active MLS
    /// group. The host must exclude unresolved MLS work, protect the entire
    /// plaintext (including the epoch authenticator), and keep a single
    /// writer. Do not send or log these bytes. No offers or approvals persist.
    pub fn encode_checkpoint(&self, current: &Roster) -> Result<Vec<u8>, Error> {
        self.check_roster(current)?;
        self.validate_history()?;
        let snapshot = Snapshot {
            format: FORMAT,
            policy_version: self.head.version,
            epoch: self.head.epoch.clone(),
            revision: self.head.revision,
            clock: self.clock,
            members: self.members.iter().map(|(p, r)| (p.into(), *r)).collect(),
            history: self.history.iter().map(StoredEvent::from).collect(),
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| Error::InvalidCheckpoint)?;
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(Error::Capacity);
        }
        Ok(bytes)
    }

    /// Resume only from exact bytes already authenticated by the trusted
    /// host. Supply the current active MLS roster, independently approved
    /// complete pin/role assignment and expected policy head. Never derive
    /// these authorities from the checkpoint. Continue the same monotonic
    /// clock. Reissue invitations and authorize any new decisions afresh.
    ///
    /// Structural checks cannot prove the provenance of historical events,
    /// detect rollback of the host's authorities, or establish freshness.
    pub fn restore_checkpoint(
        bytes: &[u8],
        current: Roster,
        approved: &[(Pin, Role)],
        expected: &Head,
    ) -> Result<Self, Error> {
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(Error::Capacity);
        }
        let snapshot: Snapshot =
            serde_json::from_slice(bytes).map_err(|_| Error::InvalidCheckpoint)?;
        if snapshot.format != FORMAT || snapshot.policy_version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if snapshot.members.len() > MAX_MEMBERS || snapshot.history.len() > HISTORY_LIMIT {
            return Err(Error::Capacity);
        }
        // A trusted, unique current roster must independently match both
        // lists. Walking the approved list prevents duplicate stored pins
        // from covering a missing assignment.
        let mut policy = Self::new(snapshot.policy_version, current, approved)?;
        if snapshot.epoch.group != policy.head.epoch.group {
            return Err(Error::WrongGroup);
        }
        if snapshot.epoch != policy.head.epoch {
            return Err(Error::WrongEpoch);
        }
        policy.head.revision = snapshot.revision;
        policy.check_head(expected)?;
        let members = snapshot
            .members
            .iter()
            .map(|(p, r)| Ok((p.pin()?, *r)))
            .collect::<Result<Vec<_>, Error>>()?;
        if members.len() != approved.len() || !approved.iter().all(|m| members.contains(m)) {
            return Err(Error::WrongRoster);
        }
        policy.members = members;
        policy.clock = snapshot.clock;
        policy.history = snapshot
            .history
            .iter()
            .map(StoredEvent::event)
            .collect::<Result<_, _>>()?;
        policy.validate_history()?;
        // Accept only the encoder's compact representation. This also rules
        // out positional arrays for structs, omitted nulls and trailing data.
        if serde_json::to_vec(&snapshot).map_err(|_| Error::InvalidCheckpoint)? != bytes {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(policy)
    }

    // Walk backwards from verified current roles. Each step recovers the
    // full preceding assignment, including the role of a departed signer.
    // No assumption about the evicted prefix or bootstrap epoch is needed.
    fn validate_history(&self) -> Result<(), Error> {
        let mut revision = self.head.revision;
        let mut epoch = self.head.epoch();
        if revision == u64::MAX || epoch == u64::MAX || self.clock == u64::MAX {
            return Err(Error::Capacity);
        }
        if self.history.len() as u64 != revision.min(HISTORY_LIMIT as u64) {
            return Err(Error::InvalidCheckpoint);
        }
        let mut members = self.members.clone();
        for event in self.history.iter().rev() {
            if event.revision != revision || event.epoch != epoch {
                return Err(Error::InvalidCheckpoint);
            }
            revision -= 1;
            let subject = members.iter().position(|(p, _)| *p == event.subject);
            match (event.action, event.previous_role, subject) {
                (Action::SelfUpdated, Some(old), Some(i))
                    if event.actor == event.subject && members[i].1 == old => {}
                (Action::RoleChanged(role), Some(old), Some(i))
                    if role != old && members[i].1 == role =>
                {
                    members[i].1 = old;
                }
                (Action::Admitted, None, Some(i)) if members[i].1 == Role::Member => {
                    members.swap_remove(i);
                }
                (Action::Removed | Action::Left, Some(old), None)
                    if members.len() < MAX_MEMBERS
                        && event.actor != event.subject
                        && !members.iter().any(|(p, _)| p.overlaps(&event.subject)) =>
                {
                    members.push((event.subject.clone(), old));
                }
                _ => return Err(Error::InvalidCheckpoint),
            }
            if !matches!(event.action, Action::RoleChanged(_)) {
                epoch = epoch.checked_sub(1).ok_or(Error::InvalidCheckpoint)?;
            }
            // Any survivor may commit a leave or update its own leaf.
            // Other decisions require admin authority before the transition.
            if !members.iter().any(|(p, r)| {
                *p == event.actor
                    && (matches!(event.action, Action::Left | Action::SelfUpdated)
                        || *r == Role::Admin)
            }) {
                return Err(Error::InvalidCheckpoint);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Role::{Admin, Member};

    fn pin(id: u8) -> Pin {
        Pin::new(&[id], &[id; 32]).unwrap()
    }

    fn roster(epoch: u8, ids: &[u8]) -> Roster {
        Roster::new(
            b"room",
            epoch.into(),
            &[epoch; 32],
            ids.iter().copied().map(pin),
        )
        .unwrap()
    }

    fn initial() -> Membership {
        Membership::new(
            VERSION,
            roster(1, &[1, 2]),
            &[(pin(1), Admin), (pin(2), Member)],
        )
        .unwrap()
    }

    fn admission(invitation: &Invitation) -> Commit<'_> {
        Commit {
            base: invitation.base(),
            committer: invitation.inviter(),
            change: Change::Admit {
                invitation,
                added: invitation.candidate(),
            },
            next_authenticator: [2; 32],
        }
    }

    fn transitions() -> Membership {
        let mut policy = initial();
        let [a, b, c] = [1, 2, 3].map(pin);
        policy.set_role(&policy.head(), &a, &b, Admin).unwrap();
        let offer = policy.invite(&policy.head(), &b, &c, 1, 30).unwrap();
        policy.approve(&offer, &c, 2).unwrap();
        let add = policy
            .authorize(&roster(1, &[1, 2]), admission(&offer), 3)
            .unwrap();
        policy.accept(add, roster(2, &[1, 2, 3]), 4).unwrap();
        let head = policy.head();
        let leave = Commit {
            base: &head,
            committer: &c,
            change: Change::Leave {
                proposer: &a,
                removed: &a,
            },
            next_authenticator: [3; 32],
        };
        let pending = policy.authorize(&roster(2, &[1, 2, 3]), leave, 5).unwrap();
        policy.accept(pending, roster(3, &[2, 3]), 6).unwrap();
        let head = policy.head();
        let remove = Commit {
            base: &head,
            committer: &b,
            change: Change::Remove { removed: &c },
            next_authenticator: [4; 32],
        };
        let pending = policy.authorize(&roster(3, &[2, 3]), remove, 7).unwrap();
        policy.accept(pending, roster(4, &[2]), 8).unwrap();
        policy
    }

    #[test]
    fn resumes_after_departure_and_removal_without_reviving_authority() {
        let bytes = transitions().encode_checkpoint(&roster(4, &[2])).unwrap();
        let head = Head::from_roster(&roster(4, &[2]), 4);
        let mut policy =
            Membership::restore_checkpoint(&bytes, roster(4, &[2]), &[(pin(2), Admin)], &head)
                .unwrap();
        assert!(policy.head() == head);
        assert!(policy.encode_checkpoint(&roster(4, &[2])).unwrap() == bytes);
        assert_eq!(policy.role(&pin(2)), Some(Admin));
        assert_eq!(policy.history()[0].action, Action::RoleChanged(Admin));
        assert_eq!(policy.history()[1].action, Action::Admitted);
        assert_eq!(policy.history()[2].action, Action::Left);
        assert_eq!(policy.history()[3].action, Action::Removed);
        for departed in [pin(1), pin(3)] {
            assert_eq!(policy.role(&departed), None);
            assert_eq!(
                policy.advance_epoch(&head, &departed, roster(5, &[2]), 8),
                Err(Error::NotMember)
            );
            assert_eq!(
                policy.invite(&head, &departed, &pin(5), 8, 12).err(),
                Some(Error::NotMember)
            );
        }
        assert_eq!(
            policy.invite(&head, &pin(2), &pin(3), 7, 12).err(),
            Some(Error::ClockRegressed)
        );
        let fresh = policy.invite(&head, &pin(2), &pin(3), 8, 12).unwrap();
        policy.approve(&fresh, &pin(3), 8).unwrap();
        let request = Commit {
            next_authenticator: [5; 32],
            ..admission(&fresh)
        };
        let pending = policy.authorize(&roster(4, &[2]), request, 9).unwrap();
        policy.accept(pending, roster(5, &[2, 3]), 10).unwrap();
        assert_eq!(policy.role(&pin(3)), Some(Member));
        assert_eq!(policy.head().revision(), 5);
        policy.encode_checkpoint(&roster(5, &[3, 2])).unwrap();
    }

    #[test]
    fn reload_discards_offers_consent_and_all_provisional_decisions() {
        let mut policy = initial();
        let [a, b, c, d] = [1, 2, 3, 4].map(pin);
        let head = policy.head();
        let current = roster(1, &[1, 2]);
        let offer = policy.invite(&head, &a, &c, 1, 10).unwrap();
        policy.approve(&offer, &c, 1).unwrap();
        let cancelled = policy.invite(&head, &a, &d, 1, 10).unwrap();
        policy.revoke(&cancelled, &a).unwrap();
        let add = policy.authorize(&current, admission(&offer), 1).unwrap();
        let remove = Commit {
            base: &head,
            committer: &a,
            change: Change::Remove { removed: &b },
            next_authenticator: [2; 32],
        };
        let pending = policy.authorize(&current, remove, 1).unwrap();
        let bytes = policy.encode_checkpoint(&current).unwrap();
        policy.revoke(&offer, &a).unwrap();
        assert!(bytes == policy.encode_checkpoint(&current).unwrap());
        drop(policy);
        let mut restored = Membership::restore_checkpoint(
            &bytes,
            roster(1, &[2, 1]),
            &[(b.clone(), Member), (a.clone(), Admin)],
            &head,
        )
        .unwrap();
        let fresh = restored.invite(&head, &a, &c, 1, 10).unwrap();
        restored.invite(&head, &a, &d, 1, 10).unwrap();
        for old in [&offer, &cancelled] {
            assert_eq!(
                restored.approve(old, old.candidate(), 1),
                Err(Error::InactiveInvitation)
            );
            assert_eq!(restored.revoke(old, &a), Err(Error::InactiveInvitation));
        }
        assert_eq!(
            restored.authorize(&current, admission(&fresh), 1).err(),
            Some(Error::ApprovalRequired)
        );
        restored.approve(&fresh, &c, 1).unwrap();
        assert_eq!(
            restored.authorize(&current, admission(&offer), 1).err(),
            Some(Error::InactiveInvitation)
        );
        assert_eq!(
            restored.accept(add, roster(2, &[1, 2, 3]), 1),
            Err(Error::InactiveDecision)
        );
        assert_eq!(
            restored.accept(pending, roster(2, &[1]), 1),
            Err(Error::InactiveDecision)
        );
        assert!(restored.head() == head && restored.history().is_empty());
    }

    #[test]
    fn current_roster_approved_roles_and_expected_head_are_independent_checks() {
        let mut policy = initial();
        let head = policy.head();
        let approved = [(pin(1), Admin), (pin(2), Member)];
        let bytes = policy.encode_checkpoint(&roster(1, &[1, 2])).unwrap();
        for (wrong, error) in [
            (
                Roster::new(b"other", 1, &[1; 32], [pin(1), pin(2)]).unwrap(),
                Error::WrongGroup,
            ),
            (
                Roster::new(b"room", 1, &[8; 32], [pin(1), pin(2)]).unwrap(),
                Error::WrongEpoch,
            ),
            (roster(2, &[1, 2]), Error::WrongEpoch),
            (roster(1, &[1, 3]), Error::WrongRoster),
            (roster(1, &[1]), Error::WrongRoster),
        ] {
            assert_eq!(policy.encode_checkpoint(&wrong).err(), Some(error));
            assert_eq!(
                Membership::restore_checkpoint(&bytes, wrong, &approved, &head).err(),
                Some(error)
            );
        }
        for wrong in [
            [(pin(1), Admin), (pin(1), Member)],
            [(pin(2), Admin), (pin(1), Member)],
            [(pin(1), Admin), (Pin::new(&[2], &[7; 32]).unwrap(), Member)],
            [(pin(1), Admin), (Pin::new(&[7], &[2; 32]).unwrap(), Member)],
        ] {
            assert_eq!(
                Membership::restore_checkpoint(&bytes, roster(1, &[1, 2]), &wrong, &head).err(),
                Some(Error::WrongRoster)
            );
        }
        let none = [(pin(1), Member), (pin(2), Member)];
        assert_eq!(
            Membership::restore_checkpoint(&bytes, roster(1, &[1, 2]), &none, &head).err(),
            Some(Error::LastAdmin)
        );
        // Even when both external lists agree, a replacement device with
        // the same identity cannot inherit the checkpoint's role.
        let replacement = Pin::new(&[2], &[7; 32]).unwrap();
        let changed = Roster::new(b"room", 1, &[1; 32], [pin(1), replacement.clone()]).unwrap();
        let updated = [(pin(1), Admin), (replacement, Member)];
        assert_eq!(
            Membership::restore_checkpoint(&bytes, changed, &updated, &head).err(),
            Some(Error::WrongRoster)
        );
        let mut unsupported = head.clone();
        unsupported.version += 1;
        assert_eq!(
            Membership::restore_checkpoint(&bytes, roster(1, &[1, 2]), &approved, &unsupported)
                .err(),
            Some(Error::UnsupportedVersion)
        );
        policy.set_role(&head, &pin(1), &pin(2), Admin).unwrap();
        policy
            .set_role(&policy.head(), &pin(2), &pin(2), Member)
            .unwrap();
        // Same MLS observation and same roles, but a different decision head.
        let latest = policy.encode_checkpoint(&roster(1, &[1, 2])).unwrap();
        let mut fork = head.clone();
        fork.epoch.authenticator = [9; 32];
        for (data, expected) in [(&bytes, policy.head()), (&latest, head), (&bytes, fork)] {
            assert_eq!(
                Membership::restore_checkpoint(data, roster(1, &[1, 2]), &approved, &expected)
                    .err(),
                Some(Error::StaleHead)
            );
        }
    }

    #[test]
    fn self_update_history_requires_the_same_member_and_role_at_that_epoch() {
        let mut policy = initial();
        let approved = [(pin(1), Admin), (pin(2), Member)];
        let current = || roster(2, &[1, 2]);
        policy
            .advance_epoch(&policy.head(), &pin(2), current(), 7)
            .unwrap();
        policy
            .set_role(&policy.head(), &pin(1), &pin(2), Admin)
            .unwrap();
        policy
            .set_role(&policy.head(), &pin(2), &pin(2), Member)
            .unwrap();
        let bytes = policy.encode_checkpoint(&current()).unwrap();
        let restore = |data: &[u8]| {
            Membership::restore_checkpoint(data, current(), &approved, &policy.head())
        };
        let mut restored = restore(&bytes).unwrap();
        assert!(restored.encode_checkpoint(&current()).unwrap() == bytes);
        assert_eq!(
            restored.advance_epoch(&restored.head(), &pin(2), roster(3, &[1, 2]), 6),
            Err(Error::ClockRegressed)
        );
        let reject = |edit: fn(&mut StoredEvent)| {
            let mut snapshot: Snapshot = serde_json::from_slice(&bytes).unwrap();
            edit(&mut snapshot.history[0]);
            assert_eq!(
                restore(&serde_json::to_vec(&snapshot).unwrap()).err(),
                Some(Error::InvalidCheckpoint)
            );
        };
        reject(|e| e.actor = (&pin(1)).into());
        reject(|e| e.subject = (&pin(1)).into());
        reject(|e| e.previous_role = Some(Admin));
        reject(|e| e.previous_role = None);
        reject(|e| e.epoch = 1);
        reject(|e| {
            e.actor = (&pin(3)).into();
            e.subject = (&pin(3)).into();
        });
    }

    #[test]
    fn rejects_inconsistent_history_even_with_the_right_current_authorities() {
        let policy = transitions();
        let bytes = policy.encode_checkpoint(&roster(4, &[2])).unwrap();
        let reject = |edit: fn(&mut Vec<StoredEvent>)| {
            let mut snapshot: Snapshot = serde_json::from_slice(&bytes).unwrap();
            edit(&mut snapshot.history);
            let changed = serde_json::to_vec(&snapshot).unwrap();
            assert!(
                Membership::restore_checkpoint(
                    &changed,
                    roster(4, &[2]),
                    &[(pin(2), Admin)],
                    &policy.head()
                )
                .is_err()
            );
        };
        reject(|h| {
            h.remove(0);
        });
        reject(|h| h.swap(1, 2));
        reject(|h| h[1].revision = 1);
        reject(|h| h[1].epoch = 3);
        reject(|h| h[0].previous_role = Some(Admin));
        reject(|h| h[0].actor = (&pin(2)).into()); // self-promotion
        reject(|h| h[1].previous_role = Some(Member));
        reject(|h| h[1].actor = (&pin(3)).into()); // self-admission
        reject(|h| h[2].action = Action::Removed); // non-admin committer
        reject(|h| h[2].previous_role = Some(Member)); // cannot have promoted 2
        reject(|h| h[2].subject.identity.clear());
        reject(|h| h[3].actor = (&pin(3)).into());
        reject(|h| h[3].subject.key = [2; 32]);
        reject(|h| h[3].subject = (&pin(2)).into());
    }

    #[test]
    fn matching_authority_cannot_override_epoch_underflow_or_exhausted_counters() {
        let bytes = transitions().encode_checkpoint(&roster(4, &[2])).unwrap();
        for (number, revision, error) in [
            (2, 4, Error::InvalidCheckpoint), // three MLS transitions
            (u64::MAX, 4, Error::Capacity),
            (4, u64::MAX, Error::Capacity),
        ] {
            let mut snapshot: Snapshot = serde_json::from_slice(&bytes).unwrap();
            snapshot.epoch.number = number;
            snapshot.revision = revision;
            if number == 2 {
                for event in &mut snapshot.history {
                    event.epoch = event.epoch.saturating_sub(2);
                }
            }
            let changed = serde_json::to_vec(&snapshot).unwrap();
            let current = Roster::new(b"room", number, &[4; 32], [pin(2)]).unwrap();
            let head = Head::from_roster(&current, revision);
            assert_eq!(
                Membership::restore_checkpoint(&changed, current, &[(pin(2), Admin)], &head).err(),
                Some(error)
            );
        }
    }

    #[test]
    fn strict_encoding_rejects_malformed_or_over_limit_state() {
        let policy = initial();
        let bytes = policy.encode_checkpoint(&roster(1, &[1, 2])).unwrap();
        let restore = |input: &[u8]| {
            Membership::restore_checkpoint(
                input,
                roster(1, &[1, 2]),
                &[(pin(1), Admin), (pin(2), Member)],
                &policy.head(),
            )
            .err()
        };
        let text = std::str::from_utf8(&bytes).unwrap();
        for changed in [
            text.replace("\"format\":1", "\"format\":2"),
            text.replace("\"policy_version\":1", "\"policy_version\":0"),
            text.replacen('{', "{\"format\":1,", 1),
            text.replacen('{', "{\"offers\":[],", 1),
            text.replacen("\"key\":", "\"extra\":0,\"key\":", 1),
            text.replace("\"Member\"", "\"Admin\""),
            text.replace("\"Member\"", "\"Owner\""),
            text.replace("\"clock\":0", "\"clock\":18446744073709551615"),
            format!("{text} "),
            format!("{text}null"),
        ] {
            assert!(restore(changed.as_bytes()).is_some());
        }
        assert_eq!(
            restore(&bytes[..bytes.len() - 1]),
            Some(Error::InvalidCheckpoint)
        );
        assert_eq!(
            restore(&vec![0; MAX_CHECKPOINT_BYTES + 1]),
            Some(Error::Capacity)
        );
        let mut snapshot: Snapshot = serde_json::from_slice(&bytes).unwrap();
        snapshot.members[1].0 = (&pin(1)).into();
        assert_eq!(
            restore(&serde_json::to_vec(&snapshot).unwrap()),
            Some(Error::WrongRoster)
        );
        snapshot.members[1].0.identity = vec![1; 256];
        assert_eq!(
            restore(&serde_json::to_vec(&snapshot).unwrap()),
            Some(Error::InvalidPin)
        );
        snapshot.members = (0..=MAX_MEMBERS)
            .map(|i| ((&pin(i as u8)).into(), Admin))
            .collect();
        assert_eq!(
            restore(&serde_json::to_vec(&snapshot).unwrap()),
            Some(Error::Capacity)
        );
    }

    #[test]
    fn full_roster_and_evicted_history_fit_and_continue_at_the_exact_revision() {
        let approved: Vec<_> = (0..MAX_MEMBERS)
            .map(|i| {
                let id = 255 - i as u8;
                (Pin::new(&[id; 255], &[id; 32]).unwrap(), Admin)
            })
            .collect();
        let current = || {
            Roster::new(
                &[255; 255],
                12,
                &[255; 32],
                approved.iter().map(|(p, _)| p.clone()),
            )
            .unwrap()
        };
        let mut policy = Membership::new(VERSION, current(), &approved).unwrap();
        for i in 0..HISTORY_LIMIT + 2 {
            let role = if i % 2 == 0 { Member } else { Admin };
            policy
                .set_role(&policy.head(), &approved[0].0, &approved[1].0, role)
                .unwrap();
        }
        let bytes = policy.encode_checkpoint(&current()).unwrap();
        let mut restored =
            Membership::restore_checkpoint(&bytes, current(), &approved, &policy.head()).unwrap();
        assert_eq!(restored.history().len(), HISTORY_LIMIT);
        assert_eq!(restored.history()[0].revision, 3);
        restored
            .set_role(&restored.head(), &approved[1].0, &approved[1].0, Member)
            .unwrap();
        assert_eq!(restored.history()[0].revision, 4);
        assert_eq!(restored.head().revision(), HISTORY_LIMIT as u64 + 3);
        let mut snapshot: Snapshot = serde_json::from_slice(&bytes).unwrap();
        snapshot
            .history
            .push(StoredEvent::from(&restored.history()[0]));
        let extra = serde_json::to_vec(&snapshot).unwrap();
        assert!(extra.len() < MAX_CHECKPOINT_BYTES);
        assert_eq!(
            Membership::restore_checkpoint(&extra, current(), &approved, &policy.head()).err(),
            Some(Error::Capacity)
        );
    }
}
