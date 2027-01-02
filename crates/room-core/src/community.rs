//! Host-local channel directory. The host supplies the authenticated actor,
//! current roster decision and verified grants on each call. Never take these
//! facts from a request. Advance the generation on membership or policy changes,
//! and retire grants before reusing an ID. Listing grants no room access.

use crate::{Error, MemberId, RoomId, group_status::Membership, printable};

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

pub enum Edit<'a> {
    Add(&'a str),
    Rename(&'a str),
    Remove,
}

pub struct ChannelList {
    community: RoomId,
    channels: Vec<Channel>,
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
            || access.grants.len() > MAX_CHANNELS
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

    /// Owners can add or remove channels; moderators and owners can rename.
    /// Each change also needs view and the matching grant for the target ID.
    pub fn apply(&mut self, access: &Access<'_>, id: RoomId, edit: Edit<'_>) -> Result<(), Error> {
        let (role, caps) = self.permissions(access, id).ok_or(Error::Unauthorized)?;
        let allowed = match &edit {
            Edit::Add(_) => role == Role::Owner && caps.add,
            Edit::Rename(_) => matches!(role, Role::Owner | Role::Moderator) && caps.rename,
            Edit::Remove => role == Role::Owner && caps.remove,
        };
        if !allowed {
            return Err(Error::Unauthorized);
        }
        let index = self.channels.iter().position(|channel| channel.id == id);
        match edit {
            Edit::Add(name) => {
                if id == self.community || index.is_some() || !printable(name, MAX_NAME_BYTES) {
                    return Err(Error::Invalid);
                }
                if self.channels.len() >= MAX_CHANNELS {
                    return Err(Error::Full);
                }
                self.channels.push(Channel {
                    id,
                    name: name.into(),
                });
            }
            Edit::Rename(name) => {
                if !printable(name, MAX_NAME_BYTES) {
                    return Err(Error::Invalid);
                }
                self.channels[index.ok_or(Error::Invalid)?].name = name.into();
            }
            Edit::Remove => {
                self.channels.remove(index.ok_or(Error::Invalid)?);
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
        list.apply(&access(&[GRANT]), A, Edit::Add("private"))
            .unwrap();
        list
    }

    #[test]
    fn requires_current_host_and_unambiguous_scoped_grant() {
        let mut list = populated();
        let mut denied = |who: Access<'_>| {
            assert!(list.visible(&who).is_empty());
            assert_eq!(list.apply(&who, A, Edit::Remove), Err(Error::Unauthorized));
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
            list.apply(&who, A, Edit::Rename("x")),
            Err(Error::Unauthorized)
        );
        who.host.as_mut().unwrap().role = Role::Moderator;
        list.apply(&who, A, Edit::Rename("renamed")).unwrap();
        assert_eq!(
            list.apply(&who, B, Edit::Add("b")),
            Err(Error::Unauthorized)
        );
        assert_eq!(list.apply(&who, A, Edit::Remove), Err(Error::Unauthorized));
        let read_only = [ChannelGrant {
            capabilities: Capabilities {
                view: true,
                ..Capabilities::default()
            },
            ..GRANT
        }];
        assert_eq!(
            list.apply(&access(&read_only), A, Edit::Rename("x")),
            Err(Error::Unauthorized)
        );
        list.apply(&access(&grants), B, Edit::Add("b")).unwrap();
        let visible = list.visible(&access(&read_only));
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "renamed");
        list.apply(&access(&grants), A, Edit::Remove).unwrap();
        assert!(list.visible(&who)[0].id == B);
        assert!(list.visible(&access(&read_only)).is_empty());
    }

    #[test]
    fn search_bounds_raw_query_bytes_before_trimming() {
        let mut list = populated();
        let who = access(&[GRANT]);
        let limit = "é".repeat(MAX_NAME_BYTES / 2);
        list.apply(&who, A, Edit::Rename(&limit)).unwrap();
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
        list.apply(&access(&grants), B, Edit::Add("Private Café"))
            .unwrap();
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
    fn invalid_edits_and_overflow_leave_directory_intact() {
        let mut list = populated();
        let who = access(&[GRANT]);
        assert_eq!(
            list.apply(&who, A, Edit::Add("duplicate")),
            Err(Error::Invalid)
        );
        for name in [" ", "bad\nname", &"x".repeat(MAX_NAME_BYTES + 1)] {
            assert_eq!(list.apply(&who, A, Edit::Rename(name)), Err(Error::Invalid));
        }
        for n in 2..=MAX_CHANNELS + 1 {
            let channel = RoomId([n as u8; 16]);
            let result = list.apply(
                &access(&[ChannelGrant { channel, ..GRANT }]),
                channel,
                Edit::Add("room"),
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
