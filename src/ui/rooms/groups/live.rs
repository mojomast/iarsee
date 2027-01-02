//! Single provisioned 32-byte group ID. UI device identifiers are the full
//! MLS signing public keys. The policy and roster compare BOTH key and
//! BasicCredential identity. The ordering transport has separate TLS pins.
use super::model::{
    Change, Direction, Entry, Intent, Pin, Private, Projection, Refusal, Request, Review, Role,
    Room,
};
use iarsee_private_store::Store;
use iarsee_room_core::printable;
use irc_mls_feasibility::{
    active,
    authority::{ReviewedAuthority, ReviewedRecord, Unconfirmed},
    durable::{self, Vault},
    membership::{self, MAX_CHECKPOINT_BYTES, MAX_MEMBERS, Membership},
    ordering::{self, Client, ReopenError},
};
use openmls::prelude::{GroupId, MlsGroup, OpenMlsProvider};
use zeroize::Zeroizing;

/// Construct only on the worker, under one exclusive host lease. The opener
/// must check independently retained minimum generations and vault revision,
/// reject unfinalized reservations and supply a dedicated policy Store.
pub struct Session {
    pub group: [u8; 32],
    pub local: membership::Pin,
    pub provider: Box<dyn Provider>,
    pub resources: Resources,
}

pub struct Resources {
    pub vault: Vault,
    pub policy: Store,
    pub client: Client,
    pub authority: Box<dyn ReviewedAuthority>,
}

/// Trusted application adapter. The roster review is separately injected in
/// Resources. Every method must be bounded and refuse on uncertainty. Never
/// use a UI pin to select a different device, vault, operator or authority.
pub trait Provider {
    /// Reserve before transact (even a read advances the native vault).
    /// A crash or error must leave a durable stop until reconciled.
    fn reserve_vault(&mut self, current: u64) -> Result<(), Refusal>;
    fn finish_vault(&mut self, committed: u64) -> Result<(), Refusal>;
    fn fresh_operator_invitation(&mut self) -> Result<Private, Refusal>;
    /// Persist independently, including after a failed policy review.
    fn preserve_floor(&mut self, generation: u64) -> Result<(), Refusal>;
    /// Supply authenticated, bounded application history, original senders,
    /// verified device bindings, processing/history conditions and permissions.
    /// Policy recovery alone cannot clear an interrupted session.
    fn room(&mut self, current: &Membership) -> Result<Room, Refusal>;
    fn card(&mut self, current: &Membership) -> Result<Option<Private>, Refusal>;
    fn inspect(&mut self, current: &Membership, card: Private) -> Result<Review, Refusal>;
    /// Recheck the exact single-use token, peer, offered role and expiry.
    fn issue(&mut self, current: &Membership, review: Intent) -> Result<Private, Refusal>;
    /// Only a separately authenticated durable departure receipt permits Ok.
    fn leave(&mut self, current: &Membership, resources: &mut Resources) -> Result<Entry, Refusal>;
    /// Host owns final authorization, durable processing and floor updates
    /// for mutations. Return UnknownOutcome on ambiguous completion.
    fn apply(
        &mut self,
        current: &Membership,
        intent: Intent,
        resources: &mut Resources,
    ) -> Result<(), Refusal>;
}

// Retain only public pins and roles from the *same* independent review
// consumed by Client::reopen. Never query again to populate the projection.
struct Capture<'a> {
    authority: &'a mut dyn ReviewedAuthority,
    group: &'a [u8],
    local: &'a membership::Pin,
    approved: Vec<(membership::Pin, membership::Role)>,
}

impl ReviewedAuthority for Capture<'_> {
    fn reviewed(
        &mut self,
        group: &[u8],
        local: &membership::Pin,
    ) -> Result<ReviewedRecord<'_>, Unconfirmed> {
        if group != self.group || local != self.local {
            return Err(Unconfirmed::Conflicting);
        }
        let record = self.authority.reviewed(group, local)?;
        if record.current.approved.len() > MAX_MEMBERS {
            return Err(Unconfirmed::Conflicting);
        }
        self.approved = record.current.approved.to_vec();
        Ok(record)
    }
}

struct Current {
    membership: Membership,
    room: Room,
}

impl Session {
    fn current(&mut self, valid: &dyn Fn() -> bool) -> Result<Current, Refusal> {
        if !valid() {
            return Err(Refusal::Changed);
        }
        let Resources {
            vault,
            policy,
            client,
            authority,
        } = &mut self.resources;
        let invitation = self.provider.fresh_operator_invitation()?;
        if !printable(&invitation, 65536) {
            return Err(Refusal::InvalidInvitation);
        }
        let (revision, bytes) = policy
            .read()
            .map_err(|_| Refusal::Locked)?
            .ok_or(Refusal::Locked)?;
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > MAX_CHECKPOINT_BYTES || revision == 0 {
            return Err(Refusal::Changed);
        }
        if !valid() {
            return Err(Refusal::Changed);
        }
        self.provider.reserve_vault(vault.revision())?;
        let roster = vault
            .transact(|p, _| {
                let group = MlsGroup::load(p.storage(), &GroupId::from_slice(&self.group))
                    .map_err(|_| durable::Error::Aborted)?
                    .ok_or(durable::Error::Aborted)?;
                if group.group_id().as_slice() != self.group {
                    return Err(durable::Error::Aborted);
                }
                active::verified_roster(&group, &self.local).map_err(|_| durable::Error::Aborted)
            })
            .map_err(|error| match error {
                durable::Error::Uncertain => Refusal::UnknownOutcome,
                durable::Error::Unavailable => Refusal::Locked,
                _ => Refusal::Changed,
            })?;
        self.provider
            .finish_vault(vault.revision())
            .map_err(|_| Refusal::UnknownOutcome)?;
        if !valid() {
            return Err(Refusal::Changed);
        }
        let mut capture = Capture {
            authority: authority.as_mut(),
            group: &self.group,
            local: &self.local,
            approved: Vec::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Refusal::Unavailable)?;
        let result =
            runtime.block_on(client.reopen(&invitation, &mut capture, roster, (revision, &bytes)));
        self.provider
            .preserve_floor(client.generation())
            .map_err(|_| Refusal::UnknownOutcome)?;
        let membership = result.map_err(|error| match error {
            ReopenError::Ordering(ordering::Error::Unavailable) => Refusal::Offline,
            ReopenError::Ordering(ordering::Error::RetentionGap) => Refusal::Gap,
            ReopenError::Ordering(ordering::Error::Removed) => Refusal::Removed,
            _ => Refusal::Changed,
        })?;
        if !valid() {
            return Err(Refusal::Changed);
        }
        let head = membership.head();
        let pin = Pin {
            group: self.group,
            local: *self.local.signing_key(),
            epoch: head.epoch(),
            revision: head.revision(),
        };
        let room = self.provider.room(&membership)?;
        if room.mailbox.is_some() {
            return Err(Refusal::Denied);
        }
        validate_room(&room, pin, &capture.approved)?;
        Ok(Current { membership, room })
    }

    pub(super) fn execute(
        &mut self,
        request: Request,
        valid: &dyn Fn() -> bool,
    ) -> Result<Projection, Refusal> {
        let Current { membership, room } = self.current(valid)?;
        let pin = room.entry.pin;
        if !valid() {
            return Err(Refusal::Changed);
        }
        if matches!(request.intent, Intent::Load) && request.ticket.pin.is_none() {
            let card = self.provider.card(&membership)?;
            if card.as_ref().is_some_and(|s| !printable(s, 65536)) {
                return Err(Refusal::InvalidCard);
            }
            return Ok(Projection::Index {
                local: pin.local,
                saved: vec![room.entry],
                card,
                allow_setup: false,
            });
        }
        // Only a read-only refresh may move the visible head forward.
        let advances = matches!(request.intent, Intent::Refresh)
            && request.ticket.pin.is_some_and(|old| {
                old.group == pin.group
                    && old.local == pin.local
                    && old.revision <= pin.revision
                    && old.epoch <= pin.epoch
            });
        if request.ticket.pin != Some(pin) && !advances {
            return Err(Refusal::Changed);
        }
        let ready = room.status.can_send();
        match request.intent {
            Intent::Resume | Intent::Refresh => Ok(Projection::Room(room)),
            Intent::InspectCard(card) if ready && room.invite => {
                if !printable(&card, 65536) {
                    return Err(Refusal::InvalidCard);
                }
                let review = self.provider.inspect(&membership, card)?;
                if review.direction != Direction::Invite
                    || review.entry.pin != pin
                    || review.entry.name != room.entry.name
                    || !printable(&review.peer.name, 80)
                    || !(1..=255).contains(&review.peer.identity.len())
                    || review.offered != Role::Member
                    || room.members.iter().any(|m| {
                        m.device == review.peer.device || m.identity == review.peer.identity
                    })
                {
                    return Err(Refusal::InvalidCard);
                }
                Ok(Projection::Review(review))
            }
            Intent::Confirm {
                direction: Direction::Invite,
                peer,
                token,
                offered: Role::Member,
            } if ready && room.invite && !room.members.iter().any(|m| m.device == peer) => {
                let code = self.provider.issue(
                    &membership,
                    Intent::Confirm {
                        direction: Direction::Invite,
                        peer,
                        token,
                        offered: Role::Member,
                    },
                )?;
                if !printable(&code, 65536) {
                    return Err(Refusal::UnknownOutcome);
                }
                Ok(Projection::Invitation {
                    entry: room.entry,
                    recipient: peer,
                    code,
                })
            }
            Intent::Change(Change::Leave) if ready && room.leave => {
                let entry = self.provider.leave(&membership, &mut self.resources)?;
                if entry.pin.group != pin.group
                    || entry.pin.local != pin.local
                    || entry.pin.revision < pin.revision
                    || entry.pin.epoch < pin.epoch
                    || !printable(&entry.name, 80)
                {
                    return Err(Refusal::UnknownOutcome);
                }
                Ok(Projection::Departed(entry))
            }
            action => {
                authorize(&room, &action)?;
                self.provider
                    .apply(&membership, action, &mut self.resources)?;
                let next = self.current(valid).map_err(|_| Refusal::UnknownOutcome)?;
                Ok(Projection::Room(next.room))
            }
        }
    }
}

fn authorize(room: &Room, intent: &Intent) -> Result<(), Refusal> {
    use iarsee_room_core::group_status::RecoveryAction;
    let ready = room.status.can_send();
    let allowed = match intent {
        Intent::Send(text) => ready && room.write && printable(text, 4096),
        Intent::Change(Change::SetRole(key, role)) => {
            ready
                && room
                    .members
                    .iter()
                    .any(|m| m.device == *key && m.change_role && m.role != *role)
        }
        Intent::Change(Change::Remove(key)) => {
            ready && room.members.iter().any(|m| m.device == *key && m.remove)
        }
        Intent::CatchUp => room.status.recovery_action() == Some(RecoveryAction::CatchUp),
        Intent::Reconnect => room.status.recovery_action() == Some(RecoveryAction::Reconnect),
        Intent::Confirm { .. } => return Err(Refusal::Expired),
        // A provisioned operator cannot establish a different group's trust.
        Intent::Create { name, .. } if !printable(name, 80) => return Err(Refusal::Changed),
        Intent::InspectInvitation { code, .. } if !printable(code, 65536) => {
            return Err(Refusal::InvalidInvitation);
        }
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(Refusal::Denied)
    }
}

pub(super) fn validate_room(
    room: &Room,
    pin: Pin,
    approved: &[(membership::Pin, membership::Role)],
) -> Result<(), Refusal> {
    if room.entry.pin != pin
        || !printable(&room.entry.name, 80)
        || approved.is_empty()
        || approved.len() > MAX_MEMBERS
        || room.members.len() != approved.len()
        || room.recent.len() > 128
        || room.status == iarsee_room_core::group_status::GroupStatus::Removed
    {
        return Err(Refusal::Changed);
    }
    let local = approved
        .iter()
        .find(|(p, _)| *p.signing_key() == pin.local)
        .ok_or(Refusal::Changed)?;
    let admin = local.1 == membership::Role::Admin;
    if room.invite && !admin {
        return Err(Refusal::Denied);
    }
    let admins = approved
        .iter()
        .filter(|(_, role)| *role == membership::Role::Admin)
        .count();
    if admin && admins == 1 && room.leave {
        return Err(Refusal::LastAdmin);
    }
    for (i, member) in room.members.iter().enumerate() {
        let role = match member.role {
            Role::Admin => membership::Role::Admin,
            Role::Member => membership::Role::Member,
        };
        if !printable(&member.name, 80)
            || room.members[..i].iter().any(|m| m.device == member.device)
            || !approved.iter().any(|(p, r)| {
                *p.signing_key() == member.device && p.identity() == member.identity && *r == role
            })
        {
            return Err(Refusal::Changed);
        }
        if (member.change_role || member.remove) && (!admin || member.device == pin.local) {
            return Err(Refusal::Denied);
        }
    }
    for line in &room.recent {
        if !printable(&line.body, 4096)
            || !printable(&line.name, 80)
            || (line.source.unconfirmed && line.sender != pin.local)
            || !room.members.iter().any(|m| {
                m.device == line.sender && m.identity == line.sender_identity && m.name == line.name
            })
        {
            return Err(Refusal::Changed);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::model::{Member, Message, Source};
    use super::*;
    use iarsee_room_core::group_status::{Connection, GroupStatus};

    const PIN: Pin = Pin {
        group: [4; 32],
        local: [1; 32],
        epoch: 4,
        revision: 9,
    };

    fn room() -> Room {
        let members = [1, 2]
            .into_iter()
            .map(|n| Member {
                name: "Shared label".into(),
                identity: vec![n],
                device: [n; 32],
                role: if n == 1 { Role::Admin } else { Role::Member },
                change_role: n == 2,
                remove: n == 2,
            })
            .collect();
        Room {
            entry: Entry {
                name: "Example".into(),
                pin: PIN,
            },
            status: GroupStatus::Current(Connection::Online),
            members,
            invite: true,
            write: true,
            mailbox: None,
            leave: false,
            recent: vec![message()],
            truncated: false,
        }
    }

    fn message() -> Message {
        Message {
            sender: [2; 32],
            sender_identity: vec![2],
            name: "Shared label".into(),
            body: Zeroizing::new("line".into()),
            source: Source {
                recovered: true,
                unconfirmed: false,
            },
        }
    }

    fn check(room: &Room) -> Result<(), Refusal> {
        let roles = [
            (
                membership::Pin::new(&[1], &[1; 32]).unwrap(),
                membership::Role::Admin,
            ),
            (
                membership::Pin::new(&[2], &[2; 32]).unwrap(),
                membership::Role::Member,
            ),
        ];
        validate_room(room, PIN, &roles)
    }

    #[test]
    fn require_exact_head_identities_keys_roles_and_cardinality() {
        let mut r = room();
        assert!(check(&r).is_ok());
        r.members.reverse();
        assert!(check(&r).is_ok());
        r.entry.pin.revision += 1;
        assert!(check(&r).is_err());
        let mut r = room();
        r.members[1].identity = vec![3];
        assert!(check(&r).is_err());
        let mut r = room();
        r.members[1].device = PIN.local;
        assert!(check(&r).is_err());
        let mut r = room();
        r.members[1].role = Role::Admin;
        assert!(check(&r).is_err());
        let mut r = room();
        r.members.truncate(1);
        assert!(check(&r).is_err());
    }

    #[test]
    fn reject_unbound_senders_excess_history_and_untrusted_labels() {
        let mut r = room();
        r.recent[0].sender_identity = vec![1];
        assert!(check(&r).is_err());
        let mut r = room();
        r.recent[0].source.unconfirmed = true;
        assert!(check(&r).is_err());
        let mut r = room();
        r.recent[0].body = Zeroizing::new("a".repeat(4097));
        assert!(check(&r).is_err());
        let mut r = room();
        r.recent.resize_with(129, message);
        assert!(check(&r).is_err());
        let mut r = room();
        r.entry.name.push('\u{202e}');
        assert!(check(&r).is_err());
    }

    #[test]
    fn no_last_admin_exit_or_self_removal_and_no_send_after_interrupt() {
        let mut r = room();
        r.leave = true;
        assert!(matches!(check(&r), Err(Refusal::LastAdmin)));
        let mut r = room();
        r.members[0].remove = true;
        assert!(matches!(check(&r), Err(Refusal::Denied)));
        let mut r = room();
        r.status = GroupStatus::InterruptedSend;
        assert!(authorize(&r, &Intent::Send(Zeroizing::new("line".into()))).is_err());
    }
}
