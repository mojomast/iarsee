//! Bridge from the host's current, reviewed MLS membership to the directory.
//! Keep one publisher per independently bound group, community and local pin.
//! Only the serialized host worker may publish or revoke. Notify GPUI after
//! every attempt, including failure. Never persist or return a cached policy.
use super::flow::{Authority, Policy};
use iarsee_room_core::{
    DeviceId, MemberId, RoomId,
    community::{ChannelGrant, HostMembership, MAX_CHANNELS, Role},
    group_status::Membership as Status,
};
use irc_mls_feasibility::{
    authority::Unconfirmed,
    membership::{Head, Membership, Pin, Role as GroupRole},
};
use std::sync::{Arc, RwLock};

/// Independently authorized directory role and exact scoped grants. The
/// host binds these to the full MLS head (including same-epoch changes),
/// full pin, and its own monotonic directory generation. No default grants.
#[derive(Clone, Copy)]
pub struct Assignment<'a> {
    pub head: &'a Head,
    pub local: &'a Pin,
    pub generation: u64,
    pub role: Role,
    pub grants: &'a [ChannelGrant],
}

pub struct Publisher {
    group: [u8; 32],
    local: Pin,
    community: RoomId,
    floor: u64,
    authority: Authority,
}

impl Publisher {
    /// `floor` is the last consumed directory generation, independently
    /// retained across restarts. Neither an MLS epoch nor a store revision
    /// substitutes for it. Never truncate the group ID to a community ID.
    pub fn new(group: [u8; 32], local: Pin, community: RoomId, floor: u64) -> Self {
        Self {
            group,
            local,
            community,
            floor,
            authority: Arc::new(RwLock::new(None)),
        }
    }

    pub fn actor(&self) -> MemberId {
        MemberId(self.community, DeviceId(*self.local.signing_key()))
    }

    pub fn authority(&self) -> Authority {
        self.authority.clone()
    }

    /// Revoke before losing freshness, changing sessions or releasing the
    /// host lease. The read lease in Review::run serializes in-flight writes.
    pub fn revoke(&mut self) {
        *self.authority.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Call only with a fresh successful Client::reopen result under the
    /// same host lease, or the refusal. Reserve `generation` independently
    /// before publication. Each attempt consumes its generation; retries
    /// need a new independent decision, including after revocation.
    pub fn publish(
        &mut self,
        current: Result<&Membership, Unconfirmed>,
        generation: u64,
        assignment: Option<Assignment<'_>>,
    ) -> Result<(), Unconfirmed> {
        let mut slot = self
            .authority
            .write()
            .map_err(|_| Unconfirmed::Unavailable)?;
        *slot = None;
        if generation <= self.floor {
            return Err(Unconfirmed::Stale);
        }
        self.floor = generation;
        let membership = current?;
        let head = membership.head();
        if head.group_id() != self.group {
            return Err(Unconfirmed::Conflicting);
        }
        let group_role = membership.role(&self.local).ok_or(Unconfirmed::Removed)?;
        let assignment = assignment.ok_or(Unconfirmed::Unavailable)?;
        if assignment.generation != generation || assignment.head != &head {
            return Err(Unconfirmed::Stale);
        }
        if assignment.local != &self.local
            || (group_role != GroupRole::Admin && assignment.role != Role::Member)
            || assignment.grants.len() > MAX_CHANNELS + 1
        {
            return Err(Unconfirmed::Conflicting);
        }
        let actor = self.actor();
        for (i, grant) in assignment.grants.iter().enumerate() {
            if grant.generation != generation {
                return Err(Unconfirmed::Stale);
            }
            if grant.member != actor
                || assignment.grants[..i]
                    .iter()
                    .any(|g| g.channel == grant.channel)
            {
                return Err(Unconfirmed::Conflicting);
            }
        }
        let policy = Policy {
            actor,
            membership: HostMembership {
                member: actor,
                state: Status::Current,
                generation,
                role: assignment.role,
            },
            grants: assignment.grants.to_vec(),
        };
        if !policy.permits_open(actor) {
            return Err(Unconfirmed::Conflicting);
        }
        *slot = Some(Arc::new(policy));
        Ok(())
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.revoke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_room_core::community::{Capabilities, Directory, Edit};
    use irc_mls_feasibility::membership::{Change, Commit, Roster, VERSION};

    const GROUP: [u8; 32] = [1; 32];
    const ROOT: RoomId = RoomId([2; 16]);
    const CHANNEL: RoomId = RoomId([3; 16]);

    fn pin(n: u8) -> Pin {
        Pin::new(&[n], &[n; 32]).unwrap()
    }

    fn roster() -> Roster {
        Roster::new(&GROUP, 7, &[4; 32], [pin(1), pin(2)]).unwrap()
    }

    fn membership() -> Membership {
        Membership::new(
            VERSION,
            roster(),
            &[(pin(1), GroupRole::Admin), (pin(2), GroupRole::Admin)],
        )
        .unwrap()
    }

    fn grants(generation: u64) -> [ChannelGrant; 2] {
        [ROOT, CHANNEL].map(|channel| ChannelGrant {
            member: MemberId(ROOT, DeviceId([2; 32])),
            generation,
            channel,
            capabilities: Capabilities {
                view: true,
                add: true,
                rename: true,
                remove: true,
            },
        })
    }

    #[test]
    fn same_epoch_demotion_requires_fresh_explicit_assignment() {
        let mut publisher = Publisher::new(GROUP, pin(2), ROOT, 0);
        let authority = publisher.authority();
        let mut m = membership();
        let original = m.head();
        let local = pin(2);
        let owner = Assignment {
            head: &original,
            local: &local,
            generation: 1,
            role: Role::Owner,
            grants: &grants(1),
        };
        publisher.publish(Ok(&m), 1, Some(owner)).unwrap();
        let before = authority.read().unwrap().clone().unwrap();
        let mut dir = Directory::create(&before.access(), "Studio").unwrap();
        dir.edit(&before.access(), CHANNEL, Edit::Add("Private"))
            .unwrap();
        m.set_role(&original, &pin(1), &local, GroupRole::Member)
            .unwrap();
        let demoted = m.head();
        assert_eq!(original.epoch(), demoted.epoch());
        assert_eq!(
            publisher.publish(
                Ok(&m),
                2,
                Some(Assignment {
                    generation: 2,
                    grants: &grants(2),
                    ..owner
                })
            ),
            Err(Unconfirmed::Stale)
        );
        assert!(authority.read().unwrap().is_none());
        assert_eq!(
            publisher.publish(
                Ok(&m),
                3,
                Some(Assignment {
                    head: &demoted,
                    generation: 3,
                    grants: &grants(3),
                    ..owner
                })
            ),
            Err(Unconfirmed::Conflicting)
        );
        publisher
            .publish(
                Ok(&m),
                4,
                Some(Assignment {
                    head: &demoted,
                    generation: 4,
                    role: Role::Member,
                    grants: &grants(4)[..1],
                    ..owner
                }),
            )
            .unwrap();
        let after = authority.read().unwrap().clone().unwrap();
        assert!(!Arc::ptr_eq(&before, &after));
        let mut restored =
            Directory::restore_authenticated(&after.access(), &dir.private_snapshot()).unwrap();
        assert!(restored.channels(&after.access(), None).unwrap().is_empty());
        assert!(restored.rename(&after.access(), "Denied").is_err());
        drop(publisher);
        assert!(authority.read().unwrap().is_none());
    }

    #[test]
    fn actual_membership_removal_clears_published_policy() {
        let mut publisher = Publisher::new(GROUP, pin(2), ROOT, 0);
        let mut m = membership();
        let base = m.head();
        let (admin, local) = (pin(1), pin(2));
        let owner = Assignment {
            head: &base,
            local: &local,
            generation: 1,
            role: Role::Owner,
            grants: &grants(1),
        };
        publisher.publish(Ok(&m), 1, Some(owner)).unwrap();
        let pending = m
            .authorize(
                &roster(),
                Commit {
                    base: &base,
                    committer: &admin,
                    change: Change::Remove { removed: &local },
                    next_authenticator: [5; 32],
                },
                1,
            )
            .unwrap();
        m.accept(
            pending,
            Roster::new(&GROUP, 8, &[5; 32], [pin(1)]).unwrap(),
            2,
        )
        .unwrap();
        assert_eq!(
            publisher.publish(Ok(&m), 2, Some(owner)),
            Err(Unconfirmed::Removed)
        );
        assert!(publisher.authority().read().unwrap().is_none());
    }

    #[test]
    fn no_fallback_on_stale_unknown_or_conflicting_authority() {
        let mut publisher = Publisher::new(GROUP, pin(2), ROOT, 5);
        let m = membership();
        let head = m.head();
        let local = pin(2);
        let role = Assignment {
            head: &head,
            local: &local,
            generation: 6,
            role: Role::Moderator,
            grants: &grants(6),
        };
        publisher.publish(Ok(&m), 6, Some(role)).unwrap();
        assert_eq!(
            publisher.publish(Ok(&m), 7, None),
            Err(Unconfirmed::Unavailable)
        );
        assert!(publisher.authority().read().unwrap().is_none());
        assert_eq!(
            publisher.publish(Ok(&m), 6, Some(role)),
            Err(Unconfirmed::Stale)
        );
        assert_eq!(
            publisher.publish(
                Ok(&m),
                8,
                Some(Assignment {
                    generation: 8,
                    ..role
                })
            ),
            Err(Unconfirmed::Stale)
        );
        let other = Pin::new(b"other", local.signing_key()).unwrap();
        assert_eq!(
            publisher.publish(
                Ok(&m),
                9,
                Some(Assignment {
                    generation: 9,
                    local: &other,
                    grants: &grants(9),
                    ..role
                })
            ),
            Err(Unconfirmed::Conflicting)
        );
        let duplicate = [grants(10)[0]; 2];
        assert_eq!(
            publisher.publish(
                Ok(&m),
                10,
                Some(Assignment {
                    generation: 10,
                    grants: &duplicate,
                    ..role
                })
            ),
            Err(Unconfirmed::Conflicting)
        );
        assert_eq!(
            publisher.publish(Err(Unconfirmed::Removed), 11, None),
            Err(Unconfirmed::Removed)
        );
        assert!(publisher.authority().read().unwrap().is_none());
    }
}
