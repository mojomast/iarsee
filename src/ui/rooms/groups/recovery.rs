//! Already provisioned installations only. All operations, including reads
//! and slot cleanup, go through Recovery. Never open this vault in `live`.
use super::{
    live::validate_room,
    model::{
        Entry, Intent, Mailbox, Member, Message, Pin, Private, Projection, Refusal, Request, Role,
        Room, Source,
    },
};
use iarsee_direct::Device;
use iarsee_room_core::{group_status::GroupConditions, printable};
use irc_mls_feasibility::{
    durable,
    membership::{self, Head, MAX_MEMBERS},
    ordering::{self, Transition},
    recovery::{Anchor, Approval, Command, Error, Output, Recovery, Witness},
};
use std::{collections::VecDeque, path::PathBuf};
use zeroize::Zeroizing;

/// Supplied by the authenticated host after verifying the saved owner and
/// original installation record. Never infer either from the group database.
pub struct Access {
    pub owner: [u8; 32],
    pub device: Device,
    pub initial: irc_mls_feasibility::provision::Assignments,
    pub service: Box<dyn Service>,
}

impl Access {
    pub(super) fn reopen(self) -> Result<Provisioned, Refusal> {
        let installed = crate::peers::identity::group_keys::open(
            self.owner,
            &self.device,
            self.initial.group(),
        )
        .map_err(|_| Refusal::Witness)?;
        if installed.assignments != self.initial {
            return Err(Refusal::Changed);
        }
        Ok(Provisioned {
            path: installed.path,
            key: installed.key,
            device: installed.device,
            group: installed.group,
            local: installed.local,
            custody: Box::new(installed.custody),
            service: self.service,
        })
    }
}

/// Exclusive worker lease, including across processes. None of these inputs
/// may be inferred from the candidate vault, UI, or operator suffix.
pub struct Provisioned {
    pub path: PathBuf,
    pub key: Zeroizing<[u8; 32]>,
    pub device: Device,
    pub group: [u8; 32],
    pub local: membership::Pin,
    pub custody: Box<dyn Custody>,
    pub service: Box<dyn Service>,
}

/// External rollback-resistant storage with whole-record CAS. The custodian
/// must independently bind this exact confidential anchor to the local MLS
/// identity, signing key, direct device, operator and group at provisioning.
pub trait Custody: Witness {
    fn bound(&self, record: &Anchor, device: &Device, local: &membership::Pin) -> bool;
}

impl Custody for crate::peers::identity::group_custody::Lease {
    fn bound(&self, record: &Anchor, device: &Device, local: &membership::Pin) -> bool {
        Self::bound(self, record, device, local)
    }
}

pub enum Phase {
    Stage,
    Register,
}

pub struct Facts {
    pub conditions: GroupConditions,
    pub mailbox: Mailbox,
    /// Current authority to hand off either a new or a previously sealed send.
    pub writable: bool,
}

fn permitted_mailbox(mut mailbox: Mailbox, writable: bool) -> Mailbox {
    if !writable {
        mailbox.retry = None;
    }
    mailbox
}

/// Host-owned authenticated transport and durable journal. Serialize through
/// dispatch. Invitations are explicit, fresh and single-use, one per phase.
/// Review is pure and requires independent approval of each exact transition.
/// Never infer successful processing from membership, registration or a timer.
pub trait Service {
    fn invitation(&mut self, phase: Phase) -> Result<Private, Refusal>;
    fn policy_time(&self) -> Result<u64, Refusal>;
    fn review(&self, base: &Head, change: &Transition) -> Approval;
    fn facts(&self, current: &Anchor) -> Result<Facts, Refusal>;
    fn title(&self, current: &Anchor) -> Result<String, Refusal>;
    fn label(&self, current: &Anchor, member: &membership::Pin) -> Result<String, Refusal>;

    /// Reserve a positive, strictly increasing ID durably. Retain the exact
    /// pending ID/wire or receive cursor across crashes; never auto-replay.
    /// After registration, facts.mailbox.retry must identify this reservation
    /// until the outgoing handoff has been durably recorded.
    fn reserve_send(&mut self, current: &Anchor, body: &str) -> Result<u64, Refusal>;
    fn next_wire(&mut self, current: &Anchor) -> Result<Option<Zeroizing<Vec<u8>>>, Refusal>;
    /// Idempotent durable handoffs keyed by group, policy, full author and ID.
    /// Return success only when clearing the corresponding MLS slot is safe.
    fn outgoing(&mut self, current: &Anchor, id: u64, wire: &[u8]) -> Result<(), Refusal>;
    fn incoming(
        &mut self,
        current: &Anchor,
        from: &membership::Pin,
        id: u64,
        body: &str,
    ) -> Result<(), Refusal>;
    fn cleared(&mut self, current: &Anchor, from: &membership::Pin, id: u64)
    -> Result<(), Refusal>;
}

// Tie the preflight and post-registration observations to every load and
// replacement performed inside Recovery. Never substitute a cached witness.
struct Checked<'a> {
    external: &'a mut dyn Custody,
    expected: Anchor,
}

impl Witness for Checked<'_> {
    fn load(&self) -> Result<Anchor, Error> {
        let actual = self.external.load()?;
        if actual != self.expected {
            return Err(Error::Witness);
        }
        Ok(actual)
    }
    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error> {
        if expected != &self.expected {
            return Err(Error::Witness);
        }
        self.external.replace(expected, next)?;
        self.expected = next.clone();
        Ok(())
    }
}

fn refusal(error: Error) -> Refusal {
    match error {
        Error::Uncertain | Error::Local(durable::Error::Uncertain) => Refusal::UnknownOutcome,
        Error::Unconfirmed | Error::Witness | Error::Local(durable::Error::Stale) => {
            Refusal::Witness
        }
        Error::SyncRequired => Refusal::SyncRequired,
        Error::Ordering(ordering::Error::Unavailable) => Refusal::Offline,
        Error::Ordering(ordering::Error::Removed) => Refusal::Removed,
        Error::Ordering(ordering::Error::RetentionGap) => Refusal::Gap,
        Error::Local(durable::Error::Unavailable) => Refusal::Locked,
        _ => Refusal::Changed,
    }
}

impl Provisioned {
    fn pin(&self, anchor: &Anchor) -> Result<Pin, Refusal> {
        let view = anchor.view();
        if view.group_id() != self.group
            || view.role(&self.local).is_none()
            || !self.custody.bound(anchor, &self.device, &self.local)
        {
            return Err(Refusal::Witness);
        }
        Ok(Pin {
            group: self.group,
            local: *self.local.signing_key(),
            epoch: view.epoch(),
            revision: view.revision(),
        })
    }

    fn run(
        &mut self,
        base: &Anchor,
        command: Command<'_>,
        valid: &dyn Fn() -> bool,
    ) -> Result<(Anchor, Output), Refusal> {
        if !valid() {
            return Err(Refusal::Changed);
        }
        let before = self.pin(base)?;
        let stage = self.service.invitation(Phase::Stage)?;
        if !printable(&stage, 65536) {
            return Err(Refusal::InvalidInvitation);
        }
        let now = self.service.policy_time()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Refusal::Unavailable)?;
        let mut witness = Checked {
            external: self.custody.as_mut(),
            expected: base.clone(),
        };
        let recovery = Recovery::open_existing(&self.path, *self.key, &self.device, &mut witness)
            .map_err(refusal)?;
        if !valid() {
            return Err(Refusal::Changed);
        }
        let pending = runtime
            .block_on(recovery.stage(&stage, command, now, |head, step| {
                if valid() {
                    self.service.review(head, step)
                } else {
                    Approval::Reject
                }
            }))
            .map_err(refusal)?;
        // From here an interruption can leave a durable candidate. Do not
        // retry or release any output on failure, even if registration ran.
        if !valid() {
            return Err(Refusal::UnknownOutcome);
        }
        let register = self
            .service
            .invitation(Phase::Register)
            .map_err(|_| Refusal::UnknownOutcome)?;
        if !valid() || stage == register || !printable(&register, 65536) {
            return Err(Refusal::UnknownOutcome);
        }
        let output = runtime
            .block_on(pending.register(&register))
            .map_err(|_| Refusal::UnknownOutcome)?;
        let ready = witness.load().map_err(|_| Refusal::UnknownOutcome)?;
        let after = self.pin(&ready).map_err(|_| Refusal::UnknownOutcome)?;
        if !valid()
            || ready.awaiting_registration()
            || ready.revision() <= base.revision()
            || ready.generation() <= base.generation()
            || after.epoch < before.epoch
            || after.revision < before.revision
            || (!matches!(command, Command::Sync) && ready.view() != base.view())
        {
            return Err(Refusal::UnknownOutcome);
        }
        Ok((ready, output))
    }
}

struct Line {
    sender: membership::Pin,
    id: u64,
    text: Private,
    recovered: bool,
}

#[derive(Default)]
struct History {
    lines: VecDeque<Line>,
    truncated: bool,
}

impl History {
    fn remember(&mut self, line: Line) -> Result<(), Refusal> {
        if let Some(old) = self
            .lines
            .iter()
            .find(|m| m.sender == line.sender && m.id == line.id)
        {
            return if old.text == line.text {
                Ok(())
            } else {
                Err(Refusal::Changed)
            };
        }
        if self.lines.len() == 128 {
            self.lines.pop_back();
            self.truncated = true;
        }
        self.lines.push_front(line);
        Ok(())
    }
}

pub(super) struct Session {
    host: Provisioned,
    installed: Option<Anchor>,
    history: History,
}

impl Session {
    pub(super) fn new(host: Provisioned) -> Self {
        Self {
            host,
            installed: None,
            history: History::default(),
        }
    }

    pub(super) fn execute(
        &mut self,
        request: Request,
        valid: &dyn Fn() -> bool,
    ) -> Result<Projection, Refusal> {
        if !valid() {
            return Err(Refusal::Changed);
        }
        let base = self.host.custody.load().map_err(refusal)?;
        let pin = self.host.pin(&base)?;
        let load = matches!(request.intent, Intent::Load);
        if self.installed.as_ref().is_some_and(|old| old != &base)
            || if load {
                request.ticket.pin.is_some()
            } else {
                self.installed.is_none()
                    || request.ticket.pin != Some(pin)
                    || base.awaiting_registration()
            }
        {
            return Err(Refusal::Changed);
        }
        let next = match request.intent {
            Intent::Load
            | Intent::Resume
            | Intent::Refresh
            | Intent::CatchUp
            | Intent::Reconnect => {
                let (ready, output) = self.host.run(&base, Command::Sync, valid)?;
                if !matches!(output, Output::Installed) {
                    return Err(Refusal::UnknownOutcome);
                }
                if ready.view() != base.view() {
                    self.history = History::default();
                }
                ready
            }
            intent => self.exchange(&base, intent, valid)?,
        };
        let room = self.project(&next)?;
        if !valid() || self.host.custody.load().as_ref() != Ok(&next) {
            return Err(Refusal::Witness);
        }
        self.installed = Some(next);
        if load {
            Ok(Projection::Index {
                local: room.entry.pin.local,
                card: None,
                allow_setup: false,
                saved: vec![room.entry],
            })
        } else {
            Ok(Projection::Room(room))
        }
    }

    fn exchange(
        &mut self,
        base: &Anchor,
        intent: Intent,
        valid: &dyn Fn() -> bool,
    ) -> Result<Anchor, Refusal> {
        let facts = self.host.service.facts(base)?;
        if !valid() || !facts.conditions.status().can_send() {
            return Err(Refusal::Denied);
        }
        let wire;
        let command = match &intent {
            Intent::Send(body)
                if facts.writable && facts.mailbox.retry.is_none() && printable(body, 4096) =>
            {
                let id = self.host.service.reserve_send(base, body)?;
                if id == 0 {
                    return Err(Refusal::Changed);
                }
                Command::Send {
                    id,
                    body: body.as_bytes(),
                }
            }
            Intent::Retry(id) if facts.writable && *id != 0 && facts.mailbox.retry == Some(*id) => {
                Command::Retry(*id)
            }
            Intent::Receive if facts.mailbox.queued && !facts.mailbox.inbox => {
                wire = self
                    .host
                    .service
                    .next_wire(base)?
                    .ok_or(Refusal::NoMessage)?;
                if wire.is_empty() || wire.len() > 32768 {
                    return Err(Refusal::Changed);
                }
                Command::Receive(&wire)
            }
            Intent::Inbox if facts.mailbox.inbox => Command::Inbox,
            _ => return Err(Refusal::Denied),
        };
        let (registered, output) = self.host.run(base, command, valid)?;
        let delivery = verify(command, output, &self.host.local, registered.view())?;
        let current = self
            .host
            .service
            .facts(&registered)
            .map_err(|_| Refusal::UnknownOutcome)?;
        if !current.conditions.status().can_send()
            || !delivery.permitted(current.writable, current.mailbox.retry)
            || self.host.custody.load().as_ref() != Ok(&registered)
            || !valid()
        {
            return Err(Refusal::UnknownOutcome);
        }
        let (sender, id, line) = match delivery {
            Delivery::Send(id, encrypted) => {
                self.host
                    .service
                    .outgoing(&registered, id, &encrypted)
                    .map_err(|_| Refusal::UnknownOutcome)?;
                let sender = self.host.local.clone();
                let line = match intent {
                    Intent::Send(text) => Some(Line {
                        sender: sender.clone(),
                        id,
                        text,
                        recovered: false,
                    }),
                    _ => None, // Retry returns ciphertext only.
                };
                (sender, id, line)
            }
            Delivery::Receive(line) => {
                self.host
                    .service
                    .incoming(&registered, &line.sender, line.id, &line.text)
                    .map_err(|_| Refusal::UnknownOutcome)?;
                (line.sender.clone(), line.id, Some(line))
            }
        };
        let clear = if sender == self.host.local {
            Command::ClearSent(id)
        } else {
            Command::ClearInbox {
                sender: &sender,
                id,
            }
        };
        let (ready, result) = self
            .host
            .run(&registered, clear, valid)
            .map_err(|_| Refusal::UnknownOutcome)?;
        if !matches!(result, Output::Installed) || !valid() {
            return Err(Refusal::UnknownOutcome);
        }
        self.host
            .service
            .cleared(&ready, &sender, id)
            .map_err(|_| Refusal::UnknownOutcome)?;
        if let Some(line) = line {
            self.history.remember(line)?;
        }
        Ok(ready)
    }

    fn project(&self, anchor: &Anchor) -> Result<Room, Refusal> {
        let pin = self.host.pin(anchor)?;
        let facts = self.host.service.facts(anchor)?;
        let approved = anchor.view().approved();
        if anchor.awaiting_registration()
            || approved.len() > MAX_MEMBERS
            || facts.mailbox.retry == Some(0)
        {
            return Err(Refusal::Witness);
        }
        let mut members = Vec::with_capacity(approved.len());
        for (device, role) in &approved {
            let name = self.host.service.label(anchor, device)?;
            if !printable(&name, 80) {
                return Err(Refusal::Changed);
            }
            members.push(Member {
                name,
                identity: device.identity().to_vec(),
                device: *device.signing_key(),
                role: match role {
                    membership::Role::Admin => Role::Admin,
                    membership::Role::Member => Role::Member,
                },
                change_role: false,
                remove: false,
            });
        }
        let mut recent = Vec::with_capacity(self.history.lines.len());
        for line in &self.history.lines {
            let author = members
                .iter()
                .find(|m| {
                    m.device == *line.sender.signing_key() && m.identity == line.sender.identity()
                })
                .ok_or(Refusal::Changed)?;
            recent.push(Message {
                sender: author.device,
                sender_identity: author.identity.clone(),
                name: author.name.clone(),
                body: line.text.clone(),
                source: Source {
                    recovered: line.recovered,
                    unconfirmed: line.sender == self.host.local,
                },
            });
        }
        let room = Room {
            entry: Entry {
                name: self.host.service.title(anchor)?,
                pin,
            },
            status: facts.conditions.status(),
            members,
            invite: false,
            leave: false,
            write: facts.writable && facts.mailbox.retry.is_none(),
            mailbox: Some(permitted_mailbox(facts.mailbox, facts.writable)),
            recent,
            truncated: self.history.truncated,
        };
        validate_room(&room, pin, &approved)?;
        Ok(room)
    }
}

enum Delivery {
    Send(u64, Zeroizing<Vec<u8>>),
    Receive(Line),
}

impl Delivery {
    fn permitted(&self, writable: bool, pending: Option<u64>) -> bool {
        match self {
            Self::Send(id, _) => writable && pending == Some(*id),
            Self::Receive(_) => true,
        }
    }
}

fn verify(
    command: Command<'_>,
    output: Output,
    local: &membership::Pin,
    view: &ordering::View,
) -> Result<Delivery, Refusal> {
    match (command, output) {
        (
            Command::Send { id: expected, .. } | Command::Retry(expected),
            Output::Outgoing { id, wire },
        ) if id == expected && id > 0 && !wire.is_empty() && wire.len() <= 32768 => {
            Ok(Delivery::Send(id, wire))
        }
        (Command::Receive(_) | Command::Inbox, Output::Incoming { sender, id, body })
            if sender != *local && id > 0 && view.role(&sender).is_some() =>
        {
            let text = std::str::from_utf8(&body).map_err(|_| Refusal::Changed)?;
            if !printable(text, 4096) {
                return Err(Refusal::Changed);
            }
            Ok(Delivery::Receive(Line {
                sender,
                id,
                text: Zeroizing::new(text.to_owned()),
                recovered: matches!(command, Command::Inbox),
            }))
        }
        _ => Err(Refusal::UnknownOutcome),
    }
}

#[cfg(test)]
#[path = "recovery/journey.rs"]
mod journey;

#[cfg(test)]
mod tests {
    use super::*;

    fn member(n: u8) -> membership::Pin {
        membership::Pin::new(&[n], &[n; 32]).unwrap()
    }

    #[test]
    fn revoked_write_blocks_retry_and_registered_handoff_but_keeps_inbox() {
        let pending = Mailbox {
            retry: Some(12),
            queued: true,
            inbox: true,
        };
        let revoked = permitted_mailbox(pending, false);
        assert!(revoked.retry.is_none() && revoked.inbox && revoked.queued);
        assert!(permitted_mailbox(pending, true) == pending);
        let send = Delivery::Send(12, Zeroizing::new(vec![1]));
        assert!(!send.permitted(false, Some(12)));
        assert!(!send.permitted(false, None));
        assert!(!send.permitted(true, Some(13)));
        assert!(send.permitted(true, Some(12)));
        assert!(!send.permitted(true, None));
    }

    fn view() -> ordering::View {
        let roster =
            membership::Roster::new(&[7; 32], 3, &[8; 32], [member(1), member(2)]).unwrap();
        let head = Head::from_roster(&roster, 4);
        ordering::View::initial(
            &head,
            &[
                (member(1), membership::Role::Admin),
                (member(2), membership::Role::Member),
            ],
        )
        .unwrap()
    }

    fn incoming(sender: membership::Pin, body: &[u8]) -> Output {
        Output::Incoming {
            sender,
            id: 1,
            body: Zeroizing::new(body.to_vec()),
        }
    }

    #[test]
    fn only_current_remote_full_pin_and_printable_body_enter_history() {
        let view = view();
        let local = member(1);
        let wrong = membership::Pin::new(&[9], member(2).signing_key()).unwrap();
        for output in [
            incoming(local.clone(), b"self"),
            incoming(wrong, b"substitution"),
            incoming(member(3), b"absent"),
            incoming(member(2), &[0xff]),
            incoming(member(2), &[b'x'; 4097]),
        ] {
            assert!(verify(Command::Inbox, output, &local, &view).is_err());
        }
        let Ok(Delivery::Receive(line)) = verify(
            Command::Inbox,
            incoming(member(2), b"recovered"),
            &local,
            &view,
        ) else {
            panic!("expected registered inbox")
        };
        assert!(line.recovered && line.sender == member(2) && line.text.as_str() == "recovered");
    }

    #[test]
    fn matching_send_and_retry_only_release_exact_wire() {
        let wire = || Output::Outgoing {
            id: 7,
            wire: Zeroizing::new(vec![1, 2, 3]),
        };
        let view = view();
        for cmd in [
            Command::Retry(7),
            Command::Send {
                id: 7,
                body: b"message",
            },
        ] {
            assert!(
                matches!(verify(cmd, wire(), &member(1), &view), Ok(Delivery::Send(7, bytes)) if bytes.as_slice() == [1,2,3])
            );
        }
        assert!(verify(Command::Retry(8), wire(), &member(1), &view).is_err());
        assert!(verify(Command::Inbox, wire(), &member(1), &view).is_err());
        assert!(matches!(refusal(Error::Unconfirmed), Refusal::Witness));
        assert!(matches!(refusal(Error::Uncertain), Refusal::UnknownOutcome));
    }

    #[test]
    fn history_is_bounded_newest_first_and_deduplicates_by_author() {
        let mut history = History::default();
        let line = |n, id, text: &str| Line {
            sender: member(n),
            id,
            text: Zeroizing::new(text.to_owned()),
            recovered: false,
        };
        for id in 1..=129 {
            assert!(history.remember(line(1, id, "line")).is_ok());
        }
        assert!(history.truncated && history.lines.len() == 128);
        assert_eq!(history.lines.front().unwrap().id, 129);
        assert!(history.remember(line(1, 129, "line")).is_ok());
        assert!(history.remember(line(1, 129, "fork")).is_err());
        assert!(history.remember(line(2, 129, "other")).is_ok());
        assert_eq!(history.lines.back().unwrap().id, 3);
    }
}
