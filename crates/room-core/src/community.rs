//! Host-local channel directory. The host supplies the authenticated actor,
//! current roster decision and verified grants on each call. Never take these
//! facts from a request. Advance the generation on membership or policy changes,
//! and retire grants before reusing an ID. Listing grants no room access.

use crate::{Error, MemberId, RoomId, group_status::Membership, printable};
use std::sync::Arc;

mod directory;
pub use directory::{Directory, MAX_DIRECTORY_BYTES};

pub const MAX_CHANNELS: usize = 128;
pub const MAX_NAME_BYTES: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Member,
    Moderator,
    Owner,
}

#[derive(Clone, Copy)]
pub struct HostMembership {
    pub member: MemberId,
    pub state: Membership,
    pub generation: u64,
    pub role: Role,
}

#[derive(Clone, Copy, Default)]
pub struct Capabilities {
    pub view: bool,
    pub add: bool,
    pub rename: bool,
    pub remove: bool,
}

#[derive(Clone, Copy)]
pub struct ChannelGrant {
    pub member: MemberId,
    pub generation: u64,
    pub channel: RoomId,
    pub capabilities: Capabilities,
}

pub struct Access<'a> {
    pub actor: MemberId,
    pub host: Option<HostMembership>,
    /// At most one grant per channel for this actor.
    pub grants: &'a [ChannelGrant],
}

pub struct Channel {
    pub id: RoomId,
    pub name: String,
}

#[derive(Clone, Copy)]
pub enum Edit<'a> {
    Add(&'a str),
    Rename(&'a str),
    Remove,
}

/// One immutable channel snapshot and one bounded proposal. Discard on cancel.
pub struct Review<'a> {
    actor: MemberId,
    generation: u64,
    channel: Arc<Channel>,
    edit: Edit<'a>,
}

impl<'a> Review<'a> {
    pub fn channel(&self) -> &Channel {
        &self.channel
    }

    pub fn edit(&self) -> Edit<'a> {
        self.edit
    }
}

pub struct ChannelList {
    community: RoomId,
    channels: Vec<Arc<Channel>>,
}

impl ChannelList {
    pub fn new(community: RoomId) -> Self {
        Self {
            community,
            channels: Vec::new(),
        }
    }

    fn permissions(&self, access: &Access<'_>, id: RoomId) -> Option<(Role, Capabilities)> {
        let host = access.host?;
        if access.actor.0 != self.community
            || host.member != access.actor
            || host.state != Membership::Current
            || host.generation == 0
            || access.grants.len() > MAX_CHANNELS + 1
            || (access.grants.len() > MAX_CHANNELS
                && !access.grants.iter().any(|g| g.channel == self.community))
        {
            return None;
        }
        let mut matches = access.grants.iter().filter(|grant| grant.channel == id);
        let grant = matches.next()?;
        if matches.next().is_some()
            || grant.member != host.member
            || grant.generation != host.generation
            || !grant.capabilities.view
        {
            return None;
        }
        Some((host.role, grant.capabilities))
    }

    /// Preserve insertion order without revealing hidden names or positions.
    pub fn visible<'a>(&'a self, access: &Access<'_>) -> Vec<&'a Channel> {
        self.channels
            .iter()
            .filter(|channel| self.permissions(access, channel.id).is_some())
            .map(Arc::as_ref)
            .collect()
    }

    /// Search visible names in insertion order using Unicode lowercase substrings.
    /// Queries must be printable and fit the name byte limit before trimming.
    /// Supply fresh host access on each search; discard results on roster changes.
    pub fn search<'a>(
        &'a self,
        access: &'a Access<'_>,
        query: &str,
    ) -> Result<Vec<&'a Channel>, Error> {
        if !printable(query, MAX_NAME_BYTES) {
            return Err(Error::Invalid);
        }
        let needle = query.trim().to_lowercase();
        let mut matches = self.visible(access);
        matches.retain(|channel| channel.name.to_lowercase().contains(needle.as_str()));
        Ok(matches)
    }

    /// Apply an immediate, synchronous edit under current host authority.
    /// This checks only the channel as it exists now. It cannot detect changes
    /// since an earlier display or approval. For deferred rename or removal,
    /// the host must call [`Self::review`] before prompting and [`Self::confirm`]
    /// with the original review and fresh access after approval.
    pub fn apply(&mut self, access: &Access<'_>, id: RoomId, edit: Edit<'_>) -> Result<(), Error> {
        if let Edit::Add(name) = edit {
            return self.add(access, id, name);
        }
        let review = self.review(access, id, edit)?;
        self.confirm(access, review)
    }

    pub fn add(&mut self, access: &Access<'_>, id: RoomId, name: &str) -> Result<(), Error> {
        let (role, caps) = self.permissions(access, id).ok_or(Error::Unauthorized)?;
        if role != Role::Owner || !caps.add {
            return Err(Error::Unauthorized);
        }
        if id == self.community
            || self.channels.iter().any(|c| c.id == id)
            || !printable(name, MAX_NAME_BYTES)
        {
            return Err(Error::Invalid);
        }
        if self.channels.len() >= MAX_CHANNELS {
            return Err(Error::Full);
        }
        self.channels.push(Arc::new(Channel {
            id,
            name: name.into(),
        }));
        Ok(())
    }

    fn authorize_edit(
        &self,
        access: &Access<'_>,
        id: RoomId,
        edit: Edit<'_>,
    ) -> Result<u64, Error> {
        let (role, caps) = self.permissions(access, id).ok_or(Error::Unauthorized)?;
        let allowed = match edit {
            Edit::Add(_) => return Err(Error::Invalid),
            Edit::Rename(_) => matches!(role, Role::Owner | Role::Moderator) && caps.rename,
            Edit::Remove => role == Role::Owner && caps.remove,
        };
        if !allowed {
            return Err(Error::Unauthorized);
        }
        if matches!(edit, Edit::Rename(name) if !printable(name, MAX_NAME_BYTES)) {
            return Err(Error::Invalid);
        }
        Ok(access.host.ok_or(Error::Unauthorized)?.generation)
    }

    /// Review an existing channel for rename or removal. Creation is immediate only.
    /// Show both `channel()` and `edit()` before asking for confirmation.
    pub fn review<'a>(
        &self,
        access: &Access<'_>,
        id: RoomId,
        edit: Edit<'a>,
    ) -> Result<Review<'a>, Error> {
        let generation = self.authorize_edit(access, id, edit)?;
        let channel = self
            .channels
            .iter()
            .find(|c| c.id == id)
            .ok_or(Error::Invalid)?;
        Ok(Review {
            actor: access.actor,
            generation,
            channel: Arc::clone(channel),
            edit,
        })
    }

    /// Consume the confirmed proposal with fresh host authority. Every rename
    /// replaces the snapshot, so reverting a name cannot revive an old review.
    pub fn confirm(&mut self, access: &Access<'_>, review: Review<'_>) -> Result<(), Error> {
        let id = review.channel.id;
        if access.actor != review.actor
            || self.authorize_edit(access, id, review.edit)? != review.generation
        {
            return Err(Error::Unauthorized);
        }
        let index = self
            .channels
            .iter()
            .position(|c| Arc::ptr_eq(c, &review.channel))
            .ok_or(Error::Invalid)?;
        match review.edit {
            Edit::Add(_) => return Err(Error::Invalid),
            Edit::Rename(name) => {
                self.channels[index] = Arc::new(Channel {
                    id,
                    name: name.into(),
                });
            }
            Edit::Remove => {
                self.channels.remove(index);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceId;

    const ROOT: RoomId = RoomId([0; 16]);
    const A: RoomId = RoomId([1; 16]);
    const B: RoomId = RoomId([2; 16]);
    const ACTOR: MemberId = MemberId(ROOT, DeviceId([3; 32]));
    const HOST: HostMembership = HostMembership {
        member: ACTOR,
        state: Membership::Current,
        generation: 7,
        role: Role::Owner,
    };
    const GRANT: ChannelGrant = ChannelGrant {
        member: ACTOR,
        generation: 7,
        channel: A,
        capabilities: Capabilities {
            view: true,
            add: true,
            rename: true,
            remove: true,
        },
    };

    fn access(grants: &[ChannelGrant]) -> Access<'_> {
        Access {
            actor: ACTOR,
            host: Some(HOST),
            grants,
        }
    }

    fn populated() -> ChannelList {
        let mut list = ChannelList::new(ROOT);
        list.add(&access(&[GRANT]), A, "private").unwrap();
        list
    }

    const ROOT_GRANT: ChannelGrant = ChannelGrant {
        channel: ROOT,
        ..GRANT
    };

    #[test]
    fn directory_restart_filters_revoked_names_and_downgraded_roles() {
        let owner = access(&[ROOT_GRANT, GRANT]);
        let mut directory = Directory::create(&owner, "Studio").unwrap();
        directory.rename(&owner, "Workshop").unwrap();
        directory.edit(&owner, A, Edit::Add("Secret")).unwrap();
        let snapshot = directory.private_snapshot();
        let grants = [
            ChannelGrant {
                generation: 8,
                ..ROOT_GRANT
            },
            GRANT,
        ];
        let mut current = access(&grants);
        current.host = Some(HostMembership {
            role: Role::Member,
            generation: 8,
            ..HOST
        });
        let mut restored = Directory::restore_authenticated(&current, &snapshot).unwrap();
        assert_eq!(restored.name(&current), Ok("Workshop"));
        assert!(
            restored
                .channels(&current, Some("secret"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(restored.name(&owner), Err(Error::Unauthorized));
        assert_eq!(restored.rename(&current, "new"), Err(Error::Unauthorized));
        assert_eq!(
            restored.edit(&current, A, Edit::Remove),
            Err(Error::Unauthorized)
        );
        assert!(Directory::restore_authenticated(&owner, &restored.private_snapshot()).is_err());
        current.host.as_mut().unwrap().state = Membership::Removed;
        assert!(restored.channels(&current, None).is_err());
        assert!(Directory::restore_authenticated(&current, &snapshot).is_err());
        assert!(Directory::restore_authenticated(&access(&[GRANT]), &snapshot).is_err());
    }

    #[test]
    fn directory_full_size_round_trip_contains_no_policy() {
        let mut grants = vec![ROOT_GRANT];
        for n in 1..=MAX_CHANNELS {
            grants.push(ChannelGrant {
                channel: RoomId([n as u8; 16]),
                ..GRANT
            });
        }
        let owner = access(&grants);
        let name = "é".repeat(MAX_NAME_BYTES / 2);
        let mut dir = Directory::create(&owner, &name).unwrap();
        for g in &grants[1..] {
            dir.edit(&owner, g.channel, Edit::Add(&name)).unwrap();
        }
        let bytes = dir.private_snapshot();
        assert!(bytes.len() <= MAX_DIRECTORY_BYTES);
        let mut member = access(&[ROOT_GRANT]);
        member.host.as_mut().unwrap().role = Role::Member;
        assert!(Directory::create(&member, "Other").is_err());
        let hidden = Directory::restore_authenticated(&member, &bytes).unwrap();
        assert!(hidden.channels(&member, None).unwrap().is_empty());
        assert_eq!(hidden.private_snapshot(), bytes);
        let restored = Directory::restore_authenticated(&owner, &bytes).unwrap();
        assert_eq!(restored.channels(&owner, None).unwrap().len(), MAX_CHANNELS);
        let mut duplicate = bytes;
        let last = duplicate.len() - MAX_NAME_BYTES - 17;
        duplicate[last..last + 16].copy_from_slice(&A.0);
        assert!(Directory::restore_authenticated(&owner, &duplicate).is_err());
    }

    #[test]
    fn directory_removal_survives_restart_and_id_reuse() {
        let mut who = access(&[ROOT_GRANT, GRANT]);
        let mut directory = Directory::create(&who, "Studio").unwrap();
        assert!(directory.can_add(&who, A));
        directory.edit(&who, A, Edit::Add("Private")).unwrap();
        who.host.as_mut().unwrap().role = Role::Moderator;
        let mut restored =
            Directory::restore_authenticated(&who, &directory.private_snapshot()).unwrap();
        restored.edit(&who, A, Edit::Rename("Café")).unwrap();
        assert_eq!(restored.channels(&who, Some("CAFÉ")).unwrap().len(), 1);
        assert_eq!(
            restored.edit(&who, A, Edit::Remove),
            Err(Error::Unauthorized)
        );
        who.host = Some(HOST);
        restored.edit(&who, A, Edit::Remove).unwrap();
        let mut restarted =
            Directory::restore_authenticated(&who, &restored.private_snapshot()).unwrap();
        assert!(restarted.channels(&who, None).unwrap().is_empty());
        assert!(!restarted.can_add(&who, A));
        assert_eq!(
            restarted.edit(&who, A, Edit::Add("Other")),
            Err(Error::Unauthorized)
        );
    }

    #[test]
    fn directory_rejects_foreign_truncated_oversized_and_ambiguous_records() {
        let who = access(&[ROOT_GRANT, GRANT]);
        let mut directory = Directory::create(&who, "Studio").unwrap();
        directory.edit(&who, A, Edit::Add("Name")).unwrap();
        let snapshot = directory.private_snapshot();
        let reject = |bytes: &[u8]| assert!(Directory::restore_authenticated(&who, bytes).is_err());
        for n in 0..snapshot.len() {
            reject(&snapshot[..n]);
        }
        reject(&vec![0; MAX_DIRECTORY_BYTES + 1]);
        for index in [4, 5, 21, snapshot.len() - 1] {
            let mut broken = snapshot.clone();
            broken[index] = 0xff;
            reject(&broken);
        }
        let mut broken = snapshot;
        broken.push(0);
        reject(&broken);
        broken.pop();
        let start = broken.len() - 21;
        broken[start..start + 16].copy_from_slice(&ROOT.0);
        reject(&broken);
    }

    #[test]
    fn requires_current_host_and_unambiguous_scoped_grant() {
        let list = populated();
        let denied = |who: Access<'_>| {
            assert!(list.visible(&who).is_empty());
            assert!(matches!(
                list.review(&who, A, Edit::Remove),
                Err(Error::Unauthorized)
            ));
        };
        denied(Access {
            host: None,
            ..access(&[GRANT])
        });
        for state in [
            Membership::Removed,
            Membership::Conflicted,
            Membership::AwaitingConfirmation,
        ] {
            denied(Access {
                host: Some(HostMembership { state, ..HOST }),
                ..access(&[GRANT])
            });
        }
        denied(access(&[]));
        denied(access(&[GRANT, GRANT]));
        for generation in [6, 8] {
            denied(access(&[ChannelGrant {
                generation,
                ..GRANT
            }]));
        }
        let other = MemberId(ROOT, DeviceId([4; 32]));
        denied(access(&[ChannelGrant {
            member: other,
            ..GRANT
        }]));
        denied(Access {
            actor: other,
            ..access(&[GRANT])
        });
        let foreign = MemberId(B, ACTOR.1);
        denied(Access {
            actor: foreign,
            host: Some(HostMembership {
                member: foreign,
                ..HOST
            }),
            grants: &[ChannelGrant {
                member: foreign,
                ..GRANT
            }],
        });
        let mut hidden = GRANT;
        hidden.capabilities.view = false;
        denied(access(&[hidden]));
        assert_eq!(list.visible(&access(&[GRANT])).len(), 1);
    }

    #[test]
    fn roles_and_capabilities_are_both_required() {
        let mut list = populated();
        let grants = [
            GRANT,
            ChannelGrant {
                channel: B,
                ..GRANT
            },
        ];
        let mut who = access(&grants);
        who.host.as_mut().unwrap().role = Role::Member;
        assert_eq!(
            list.review(&who, A, Edit::Rename("x")).err(),
            Some(Error::Unauthorized)
        );
        who.host.as_mut().unwrap().role = Role::Moderator;
        let rename = list.review(&who, A, Edit::Rename("renamed")).unwrap();
        list.confirm(&who, rename).unwrap();
        assert_eq!(list.add(&who, B, "b"), Err(Error::Unauthorized));
        assert!(matches!(
            list.review(&who, A, Edit::Remove),
            Err(Error::Unauthorized)
        ));
        let read_only = [ChannelGrant {
            capabilities: Capabilities {
                view: true,
                ..Capabilities::default()
            },
            ..GRANT
        }];
        assert_eq!(
            list.review(&access(&read_only), A, Edit::Rename("x")).err(),
            Some(Error::Unauthorized)
        );
        list.add(&access(&grants), B, "b").unwrap();
        let visible = list.visible(&access(&read_only));
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "renamed");
        let remove = list.review(&access(&grants), A, Edit::Remove).unwrap();
        list.confirm(&access(&grants), remove).unwrap();
        assert!(list.visible(&who)[0].id == B);
        assert!(list.visible(&access(&read_only)).is_empty());
    }

    #[test]
    fn immediate_apply_checks_current_authority_and_invalidates_pending_review() {
        let mut list = ChannelList::new(ROOT);
        let who = access(&[GRANT]);
        list.apply(&who, A, Edit::Add("first")).unwrap();
        let pending = list.review(&who, A, Edit::Remove).unwrap();
        list.apply(&who, A, Edit::Rename("second")).unwrap();
        assert_eq!(list.confirm(&who, pending), Err(Error::Invalid));
        assert_eq!(
            list.apply(&access(&[]), A, Edit::Remove),
            Err(Error::Unauthorized)
        );
        assert_eq!(list.visible(&who)[0].name, "second");
        list.apply(&who, A, Edit::Remove).unwrap();
        assert!(list.visible(&who).is_empty());
        assert!(matches!(
            list.review(&who, A, Edit::Add("third")),
            Err(Error::Invalid)
        ));
    }

    #[test]
    fn review_binds_exact_channel_and_proposal_even_after_name_reversion() {
        let mut list = populated();
        let who = access(&[GRANT]);
        let delete = list.review(&who, A, Edit::Remove).unwrap();
        let stale = list.review(&who, A, Edit::Rename("other")).unwrap();
        let rename = list.review(&who, A, Edit::Rename("Private")).unwrap();
        assert!(rename.channel().id == A);
        assert_eq!(rename.channel().name, "private");
        assert!(matches!(rename.edit(), Edit::Rename("Private")));
        list.confirm(&who, rename).unwrap();
        assert_eq!(list.confirm(&who, delete), Err(Error::Invalid));
        assert_eq!(list.visible(&who)[0].name, "Private");
        let revert = list.review(&who, A, Edit::Rename("private")).unwrap();
        list.confirm(&who, revert).unwrap();
        assert_eq!(list.confirm(&who, stale), Err(Error::Invalid));
        assert_eq!(list.visible(&who)[0].name, "private");
    }

    #[test]
    fn confirmation_rechecks_actor_generation_membership_and_grants() {
        let mut list = populated();
        let who = access(&[GRANT]);
        let mut deny = |current: Access<'_>| {
            let review = list.review(&who, A, Edit::Remove).unwrap();
            assert_eq!(list.confirm(&current, review), Err(Error::Unauthorized));
        };
        deny(Access {
            host: Some(HostMembership {
                generation: 8,
                ..HOST
            }),
            ..access(&[ChannelGrant {
                generation: 8,
                ..GRANT
            }])
        });
        let other = MemberId(ROOT, DeviceId([4; 32]));
        deny(Access {
            actor: other,
            host: Some(HostMembership {
                member: other,
                ..HOST
            }),
            grants: &[ChannelGrant {
                member: other,
                ..GRANT
            }],
        });
        deny(Access {
            host: Some(HostMembership {
                state: Membership::Removed,
                ..HOST
            }),
            ..access(&[GRANT])
        });
        deny(Access {
            host: Some(HostMembership {
                role: Role::Moderator,
                ..HOST
            }),
            ..access(&[GRANT])
        });
        let mut revoked = GRANT;
        revoked.capabilities.remove = false;
        deny(access(&[revoked]));
        assert_eq!(list.visible(&who)[0].name, "private");
    }

    #[test]
    fn search_bounds_raw_query_bytes_before_trimming() {
        let mut list = populated();
        let who = access(&[GRANT]);
        let limit = "é".repeat(MAX_NAME_BYTES / 2);
        let rename = list.review(&who, A, Edit::Rename(&limit)).unwrap();
        list.confirm(&who, rename).unwrap();
        assert_eq!(list.search(&who, &limit).unwrap().len(), 1);
        for query in ["", "  ", "a\nb", "\u{202e}x", &format!("{limit} ")] {
            assert!(matches!(list.search(&who, query), Err(Error::Invalid)));
        }
    }

    #[test]
    fn search_rechecks_visibility_after_generation_change_and_removal() {
        let mut list = populated();
        let grants = [
            GRANT,
            ChannelGrant {
                channel: B,
                ..GRANT
            },
        ];
        list.add(&access(&grants), B, "Private Café").unwrap();
        let mut who = access(&grants[1..]);
        who.host.as_mut().unwrap().role = Role::Member;
        let hits = list.search(&who, "  RiVa  ").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].id == B);
        assert_eq!(list.search(&who, "CAFÉ").unwrap().len(), 1);
        who.host.as_mut().unwrap().generation += 1;
        assert!(list.search(&who, "CAFÉ").unwrap().is_empty());
        who.host = Some(HostMembership {
            state: Membership::Removed,
            ..HOST
        });
        assert!(list.search(&who, "private").unwrap().is_empty());
    }

    #[test]
    fn search_tracks_edits_and_late_approvals_across_membership_changes() {
        let mut list = populated();
        let mut who = access(&[GRANT]);
        let id = list.search(&who, "private").unwrap()[0].id;
        list.apply(&who, id, Edit::Rename("archive")).unwrap();
        assert!(list.search(&who, "private").unwrap().is_empty());

        let hit = list.search(&who, "archive").unwrap()[0];
        let pending = list.review(&who, hit.id, Edit::Remove).unwrap();
        who.host.as_mut().unwrap().state = Membership::Removed;
        assert!(list.search(&who, "archive").unwrap().is_empty());

        let renewed = [ChannelGrant {
            generation: 8,
            ..GRANT
        }];
        let mut current = access(&renewed);
        current.host.as_mut().unwrap().generation = 8;
        assert_eq!(list.confirm(&current, pending), Err(Error::Unauthorized));
        let restored = list.search(&current, "archive").unwrap()[0];
        assert!(restored.id == id);
        let late = list
            .review(&current, restored.id, Edit::Rename("private"))
            .unwrap();
        let remove = list.review(&current, restored.id, Edit::Remove).unwrap();
        list.confirm(&current, remove).unwrap();
        assert_eq!(list.confirm(&current, late), Err(Error::Invalid));
        for query in ["archive", "private"] {
            assert!(list.search(&current, query).unwrap().is_empty());
        }
    }

    #[test]
    fn invalid_edits_and_overflow_leave_directory_intact() {
        let mut list = populated();
        let who = access(&[GRANT]);
        assert_eq!(list.add(&who, A, "duplicate"), Err(Error::Invalid));
        for name in [" ", "bad\nname", &"x".repeat(MAX_NAME_BYTES + 1)] {
            assert_eq!(
                list.review(&who, A, Edit::Rename(name)).err(),
                Some(Error::Invalid)
            );
        }
        for n in 2..=MAX_CHANNELS + 1 {
            let channel = RoomId([n as u8; 16]);
            let result = list.add(
                &access(&[ChannelGrant { channel, ..GRANT }]),
                channel,
                "room",
            );
            assert_eq!(
                result,
                if n <= MAX_CHANNELS {
                    Ok(())
                } else {
                    Err(Error::Full)
                }
            );
        }
        assert_eq!(list.channels.len(), MAX_CHANNELS);
        assert_eq!(list.visible(&who)[0].name, "private");
    }
}
