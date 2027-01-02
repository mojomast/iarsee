//! One ephemeral Studio instance per authenticated, ordered two-device room.
//! The room creator is actor 0 on both devices. No operation supplies an actor.
use iarsee_room_core::{AppId, InstanceId, Operation, RoomId};
pub use iarsee_studio::live::Edit;
use iarsee_studio::{Project, View, live::Live};
use sha2::{Digest, Sha256};
use std::sync::{Arc, OnceLock};

mod history;
pub(super) use history::Logs;
pub use history::{EditComparison, EditRelation, History, Reconciliation};

const MAX_DATA: usize = 2048;
const OFFER_HEADER: usize = 17;

pub(crate) fn check_size(project: &Project) -> Result<(), String> {
    if serde_json::to_vec(project).map_err(|_| INVALID)?.len() + OFFER_HEADER > MAX_DATA {
        return Err("Studio offer exceeds 2,048 bytes.".into());
    }
    Ok(())
}
const INVALID: &str = "Invalid Studio operation.";
const STALE: &str = "This Studio instance is no longer available.";
const INACTIVE: &str = "Both devices must approve this Studio project first.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Offered,
    Review,
    Recovery,
    Waiting,
    Sync,
    Receiving,
    Active,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub project: Project,
    pub digest: [u8; 32],
    pub instance: [u8; 16],
    pub phase: Phase,
    pub view: Option<View>,
    pub progress: [u64; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Share(Project),
    Approve,
    Sync,
    Stop,
    Edit(Edit),
}

fn app_id() -> AppId {
    AppId(Sha256::digest(b"iarsee.studio.v1").into())
}

pub(crate) fn handles(op: &Operation) -> bool {
    op.app == app_id()
}

enum State {
    Offered,
    Review,
    Live(Box<Live>, Step),
}

#[derive(Clone, Copy)]
enum Step {
    Recovery,
    PeerApproved,
    Waiting,
    Sync,
    PeerSynced,
    Receiving,
    Active,
}

pub(super) struct Recovery {
    pub(super) instance: [u8; 16],
    room: RoomId,
    actor: usize,
    project: Project,
    digest: [u8; 32],
    live: Box<Live>,
}

// H | count | count tagged edits. Position implies sequence; the ordered
// authenticated channel supplies the actor. Never relay the other slot.
const HISTORY_LIMIT: usize = 50;

fn history_data(live: &Live, actor: usize) -> Result<Vec<u8>, String> {
    let edits = live.history(actor).ok_or(INVALID)?;
    if edits.len() > HISTORY_LIMIT {
        return Err(INVALID.into());
    }
    let mut data = vec![b'H', edits.len() as u8];
    for edit in edits {
        append_edit(&mut data, edit)?;
    }
    Ok(data)
}

fn append_edit(data: &mut Vec<u8>, edit: &Edit) -> Result<(), String> {
    let index = |n| u8::try_from(n).map_err(|_| INVALID);
    match edit {
        Edit::Increment { control } => data.extend([b'I', index(*control)?]),
        Edit::Vote { control, option } => data.extend([b'V', index(*control)?, index(*option)?]),
    }
    Ok(())
}

fn merge_history(
    project: &Project,
    live: &Live,
    actor: usize,
    count: u8,
    mut bytes: &[u8],
) -> Result<Live, String> {
    let n = usize::from(count);
    if n > HISTORY_LIMIT
        || !(2 * n..=3 * n).contains(&bytes.len())
        || n < live.history(actor).ok_or(INVALID)?.len()
    {
        return Err(INVALID.into());
    }
    // Live::apply checks every known sequence for an exact replay. Stage
    // the entire suffix too, so even a malformed last vote has no effect.
    let mut next = live.rebuild(project, actor, actor)?;
    for sequence in 1..=count {
        let (edit, rest) = match bytes {
            [b'I', control, rest @ ..] => (
                Edit::Increment {
                    control: (*control).into(),
                },
                rest,
            ),
            [b'V', control, option, rest @ ..] => (
                Edit::Vote {
                    control: (*control).into(),
                    option: (*option).into(),
                },
                rest,
            ),
            _ => return Err(INVALID.into()),
        };
        next.apply(actor, sequence.into(), edit)?;
        bytes = rest;
    }
    if !bytes.is_empty() {
        return Err(INVALID.into());
    }
    Ok(next)
}

struct Session {
    project: Project,
    digest: [u8; 32],
    instance: [u8; 16],
    state: State,
}

impl Session {
    fn active(&mut self) -> Result<&mut Live, String> {
        match &mut self.state {
            State::Live(live, Step::Active) => Ok(live),
            _ => Err(INACTIVE.into()),
        }
    }

    fn operation(&self, data: Vec<u8>) -> Operation {
        Operation {
            app: app_id(),
            instance: InstanceId(self.instance),
            data,
        }
    }
}

pub(crate) struct Studio {
    room: RoomId,
    creator: bool,
    // Offer serials survive Stop, including offers that lost a race.
    sent: u64,
    received: u64,
    current: Option<Session>,
    checkpoint: Option<Arc<OnceLock<Recovery>>>,
    restored: bool,
}

impl Drop for Studio {
    fn drop(&mut self) {
        let Some(slot) = self.checkpoint.take() else {
            return;
        };
        if let Some(Session {
            project,
            digest,
            instance,
            state: State::Live(live, _),
        }) = self.current.take()
        {
            let _ = slot.set(Recovery {
                instance,
                room: self.room,
                actor: usize::from(!self.creator),
                project,
                digest,
                live,
            });
        }
    }
}

impl Studio {
    pub(crate) fn new(room: RoomId, creator: bool) -> Self {
        Self {
            room,
            creator,
            sent: 0,
            received: 0,
            current: None,
            checkpoint: None,
            restored: false,
        }
    }

    pub(super) fn checkpoint_on_drop(&mut self, slot: Arc<OnceLock<Recovery>>) {
        self.checkpoint = Some(slot);
    }

    // Caller authenticates the previous room and pins before handing us its checkpoint.
    pub(super) fn restore(&mut self, prior: &Recovery) -> Result<(), String> {
        if self.restored
            || self.current.is_some()
            || self.sent != 0
            || self.received != 0
            || self.room == prior.room
        {
            return Err(STALE.into());
        }
        check_size(&prior.project)?;
        let digest: [u8; 32] = Sha256::digest(iarsee_studio::export(&prior.project)?).into();
        if prior.instance == [0; 16] || prior.digest != digest {
            return Err(INVALID.into());
        }
        let live = prior
            .live
            .rebuild(&prior.project, prior.actor, usize::from(!self.creator))?;
        let hash = Sha256::new()
            .chain_update(b"iarsee.studio.recovery.v1")
            .chain_update(self.room.0)
            .chain_update(prior.instance)
            .chain_update(prior.digest)
            .finalize();
        if hash[..16] == prior.instance || hash[..16] == [0; 16] {
            return Err(STALE.into());
        }
        self.current = Some(Session {
            project: prior.project.clone(),
            digest: prior.digest,
            instance: hash[..16].try_into().unwrap(),
            state: State::Live(Box::new(live), Step::Recovery),
        });
        self.restored = true;
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Option<Snapshot> {
        let session = self.current.as_ref()?;
        let (phase, view, progress) = match &session.state {
            State::Offered => (Phase::Offered, None, [0; 2]),
            State::Review => (Phase::Review, None, [0; 2]),
            State::Live(live, Step::Active) => (Phase::Active, Some(live.view()), live.progress()),
            State::Live(_, Step::Recovery | Step::PeerApproved) => (Phase::Recovery, None, [0; 2]),
            State::Live(_, Step::Waiting) => (Phase::Waiting, None, [0; 2]),
            State::Live(_, Step::Sync | Step::PeerSynced) => (Phase::Sync, None, [0; 2]),
            State::Live(_, Step::Receiving) => (Phase::Receiving, None, [0; 2]),
        };
        Some(Snapshot {
            project: session.project.clone(),
            digest: session.digest,
            instance: session.instance,
            phase,
            view,
            progress,
        })
    }

    fn proposal(
        &self,
        project: Project,
        from_creator: bool,
        serial: u64,
        seen: u64,
    ) -> Result<Session, String> {
        let canonical = iarsee_studio::export(&project).map_err(|_| "Invalid Studio project.")?;
        let digest: [u8; 32] = Sha256::digest(canonical).into();
        let hash = Sha256::new()
            .chain_update(app_id().0)
            .chain_update(self.room.0)
            .chain_update([u8::from(from_creator)])
            .chain_update(serial.to_be_bytes())
            .chain_update(seen.to_be_bytes())
            .chain_update(digest)
            .finalize();
        Ok(Session {
            project,
            digest,
            instance: hash[..16].try_into().unwrap(),
            state: if from_creator == self.creator {
                State::Offered
            } else {
                State::Review
            },
        })
    }

    pub(crate) fn local(
        &mut self,
        request: Request,
        expected: Option<[u8; 16]>,
    ) -> Result<Operation, String> {
        let actor = usize::from(!self.creator);
        let current = self
            .current
            .as_mut()
            .filter(|s| Some(s.instance) == expected);
        match request {
            Request::Share(project) => {
                if expected.is_some() || self.current.is_some() {
                    return Err("Stop the current Studio project before sharing.".into());
                }
                let serial = self.sent.checked_add(1).ok_or(INVALID)?;
                let session = self.proposal(project, self.creator, serial, self.received)?;
                // O | sender serial | last peer serial seen | compact v2 project
                let mut data = vec![b'O'];
                data.extend(serial.to_be_bytes());
                data.extend(self.received.to_be_bytes());
                serde_json::to_writer(&mut data, &session.project).map_err(|_| INVALID)?;
                if data.len() > MAX_DATA {
                    return Err("Studio offer exceeds 2,048 bytes.".into());
                }
                let op = session.operation(data);
                self.sent = serial;
                self.current = Some(session);
                Ok(op)
            }
            Request::Approve => {
                let session = current.ok_or(STALE)?;
                if let State::Live(_, step) = &mut session.state {
                    *step = match *step {
                        Step::Recovery => Step::Waiting,
                        Step::PeerApproved => Step::Sync,
                        _ => return Err(INVALID.into()),
                    };
                    return Ok(session.operation(vec![b'R']));
                }
                if !matches!(session.state, State::Review) {
                    return Err("Only a received Studio offer can be approved.".into());
                }
                session.state = State::Live(Box::new(Live::new(&session.project)?), Step::Active);
                let mut data = vec![b'A'];
                data.extend(session.digest);
                Ok(session.operation(data))
            }
            Request::Sync => {
                let session = current.ok_or(STALE)?;
                let State::Live(live, step) = &mut session.state else {
                    return Err(INVALID.into());
                };
                let next = match *step {
                    Step::Sync => Step::Receiving,
                    Step::PeerSynced => Step::Active,
                    _ => return Err(INVALID.into()),
                };
                let data = history_data(live, actor)?;
                *step = next;
                Ok(session.operation(data))
            }
            Request::Stop => {
                let op = current.ok_or(STALE)?.operation(vec![b'S']);
                self.current = None;
                Ok(op)
            }
            Request::Edit(edit) => {
                let session = current.ok_or(STALE)?;
                let live = session.active()?;
                let sequence = u8::try_from(live.progress()[actor] + 1).map_err(|_| INVALID)?;
                let mut data = Vec::with_capacity(4);
                append_edit(&mut data, &edit)?;
                data.insert(1, sequence);
                live.apply(actor, sequence.into(), edit)?;
                Ok(session.operation(data))
            }
        }
    }

    pub(crate) fn remote(&mut self, op: Operation) -> Result<(), String> {
        if !handles(&op) || !(1..=MAX_DATA).contains(&op.data.len()) {
            return Err(INVALID.into());
        }
        let instance = op.instance.0;
        if let [b'O', bytes @ ..] = op.data.as_slice() {
            return self.receive_offer(instance, bytes);
        }
        let Some(session) = self.current.as_mut().filter(|s| s.instance == instance) else {
            // A stop can cross an approval, an edit or another stop.
            return Ok(());
        };
        let actor = usize::from(self.creator);
        match op.data.as_slice() {
            [b'S'] => self.current = None,
            [b'R'] => {
                let State::Live(_, step) = &mut session.state else {
                    return Err(INVALID.into());
                };
                *step = match *step {
                    Step::Recovery => Step::PeerApproved,
                    Step::Waiting => Step::Sync,
                    _ => return Err(INVALID.into()),
                };
            }
            [b'H', count, bytes @ ..] => {
                let State::Live(live, step) = &mut session.state else {
                    return Err(INVALID.into());
                };
                let next = match *step {
                    Step::Sync => Step::PeerSynced,
                    Step::Receiving => Step::Active,
                    _ => return Err(INVALID.into()),
                };
                **live = merge_history(&session.project, live, actor, *count, bytes)?;
                *step = next;
            }
            [b'A', digest @ ..] if digest == session.digest => match session.state {
                State::Offered => {
                    session.state =
                        State::Live(Box::new(Live::new(&session.project)?), Step::Active);
                }
                State::Live(_, Step::Active) => {} // A repeated approval must never reset progress.
                _ => return Err(INVALID.into()),
            },
            [b'I', sequence, control] => {
                let edit = Edit::Increment {
                    control: (*control).into(),
                };
                session.active()?.apply(actor, (*sequence).into(), edit)?;
            }
            [b'V', sequence, control, option] => {
                let edit = Edit::Vote {
                    control: (*control).into(),
                    option: (*option).into(),
                };
                session.active()?.apply(actor, (*sequence).into(), edit)?;
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }

    fn receive_offer(&mut self, instance: [u8; 16], bytes: &[u8]) -> Result<(), String> {
        let (serial, rest) = bytes.split_first_chunk::<8>().ok_or(INVALID)?;
        let (seen, json) = rest.split_first_chunk::<8>().ok_or(INVALID)?;
        let serial = u64::from_be_bytes(*serial);
        let seen = u64::from_be_bytes(*seen);
        if serial <= self.received {
            return Ok(());
        }
        if serial != self.received + 1 || seen > self.sent {
            return Err(INVALID.into());
        }
        let project = iarsee_studio::decode(json).map_err(|_| INVALID)?;
        let session = self.proposal(project, !self.creator, serial, seen)?;
        if session.instance != instance {
            return Err(INVALID.into());
        }
        self.received = serial;
        // The creator wins crossed offers. Check what the sender had seen even
        // when idle: our winning offer may already have been withdrawn locally
        // while their losing offer was still in flight.
        let crossed = seen < self.sent;
        if crossed && self.creator {
            return Ok(());
        }
        match self.current.as_ref().map(|s| &s.state) {
            None => self.current = Some(session),
            Some(State::Offered) if crossed => self.current = Some(session),
            _ => {} // Never replace a reviewed or active package.
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_studio::{Control, bundled_project};

    fn pair() -> (Studio, Studio) {
        let room = RoomId([7; 16]);
        (Studio::new(room, true), Studio::new(room, false))
    }

    fn share(sender: &mut Studio) -> Operation {
        sender
            .local(Request::Share(bundled_project()), None)
            .unwrap()
    }

    fn increment() -> Request {
        Request::Edit(Edit::Increment { control: 1 })
    }

    fn checkpoint(mut studio: Studio) -> Option<Recovery> {
        let slot = Arc::new(OnceLock::new());
        studio.checkpoint_on_drop(slot.clone());
        drop(studio);
        Arc::into_inner(slot).unwrap().into_inner()
    }

    fn interrupted() -> (Recovery, Recovery) {
        let (mut a, mut b) = pair();
        let offer = share(&mut a);
        let id = Some(offer.instance.0);
        b.remote(offer).unwrap();
        a.remote(b.local(Request::Approve, id).unwrap()).unwrap();
        b.remote(a.local(increment(), id).unwrap()).unwrap();
        // Disconnect with an undelivered suffix in each direction.
        a.local(
            Request::Edit(Edit::Vote {
                control: 2,
                option: 1,
            }),
            id,
        )
        .unwrap();
        b.local(increment(), id).unwrap();
        (checkpoint(a).unwrap(), checkpoint(b).unwrap())
    }

    #[test]
    fn retry_swaps_roles_and_requires_both_local_actions_even_when_peer_goes_first() {
        for crossed in [false, true] {
            let (left, right) = interrupted();
            let mut a = Studio::new(RoomId([8; 16]), false);
            let mut b = Studio::new(RoomId([8; 16]), true);
            a.restore(&left).unwrap();
            b.restore(&right).unwrap();
            let pending = a.snapshot().unwrap();
            let id = Some(pending.instance);
            assert_eq!(b.snapshot(), Some(pending.clone()));
            assert_ne!(pending.instance, left.instance);
            assert_eq!(pending.phase, Phase::Recovery);
            assert!(pending.view.is_none());
            assert_eq!(pending.progress, [0; 2]);
            assert!(a.local(Request::Approve, Some(left.instance)).is_err());
            let r = a.local(Request::Approve, id).unwrap();
            assert_eq!(r.data, [b'R']);
            assert_eq!(a.snapshot().unwrap().phase, Phase::Waiting);
            assert!(a.local(Request::Sync, id).is_err());
            if !crossed {
                b.remote(r.clone()).unwrap();
                assert_eq!(b.snapshot(), Some(pending));
            }
            a.remote(b.local(Request::Approve, id).unwrap()).unwrap();
            if crossed {
                b.remote(r).unwrap();
            }
            assert_eq!(a.snapshot().unwrap().phase, Phase::Sync);
            let h = a.local(Request::Sync, id).unwrap();
            assert_eq!(h.data, [b'H', 2, b'I', 1, b'V', 2, 1]);
            assert_eq!(a.snapshot().unwrap().phase, Phase::Receiving);
            if !crossed {
                b.remote(h.clone()).unwrap();
                assert_eq!(b.snapshot().unwrap().phase, Phase::Sync);
            }
            for side in [&mut a, &mut b] {
                assert!(side.snapshot().unwrap().view.is_none());
                assert!(side.local(increment(), id).is_err());
            }
            let reply = b.local(Request::Sync, id).unwrap();
            assert_eq!(reply.data, [b'H', 1, b'I', 1]);
            a.remote(reply).unwrap();
            if crossed {
                b.remote(h).unwrap();
            }
            assert_eq!(a.snapshot(), b.snapshot());
            assert_eq!(a.snapshot().unwrap().progress, [1, 2]);
            b.remote(a.local(increment(), id).unwrap()).unwrap();
            assert_eq!(b.snapshot().unwrap().progress, [1, 3]);
        }
    }

    #[test]
    fn history_requires_consent_exact_prefix_and_atomic_bounded_replay() {
        let (_, right) = interrupted();
        let mut b = Studio::new(RoomId([9; 16]), false);
        b.restore(&right).unwrap();
        let id = Some(b.snapshot().unwrap().instance);
        let mut op = b.local(Request::Approve, id).unwrap();
        let mut approval = vec![b'A'];
        approval.extend(right.digest);
        for data in [
            approval,
            vec![b'H', 1, b'I', 1],
            vec![b'I', 2, 1],
            vec![b'R', 0],
        ] {
            assert!(b.remote(Operation { data, ..op.clone() }).is_err());
        }
        b.remote(op.clone()).unwrap();
        b.local(Request::Sync, id).unwrap();
        let mut excessive = vec![b'H', 51];
        excessive.extend([b'I', 1].repeat(51));
        for data in [
            excessive,
            vec![b'H', 0],
            vec![b'H', 1, b'V', 2, 1],
            vec![b'H', 1, b'I', 1, 0],
            vec![b'H', 2, b'I', 1, b'V', 2],
            vec![b'H', 3, b'I', 1, b'I', 1, b'V', 2, 99],
        ] {
            assert!(b.remote(Operation { data, ..op.clone() }).is_err());
            assert_eq!(b.snapshot().unwrap().phase, Phase::Receiving);
        }
        op.data = vec![b'H', 50, b'I', 1];
        op.data.extend([b'V', 2, 0].repeat(49));
        b.remote(op.clone()).unwrap();
        assert_eq!(b.snapshot().unwrap().progress, [50, 1]);
        assert!(b.remote(op).is_err());
    }

    #[test]
    fn interrupted_recovery_retains_history_but_never_consent_or_stopped_instances() {
        let (mut a, mut b) = pair();
        b.remote(share(&mut a)).unwrap();
        assert!(checkpoint(a).is_none());
        assert!(checkpoint(b).is_none());
        let (left, right) = interrupted();
        let mut fresh = Studio::new(RoomId([8; 16]), true);
        let mut peer = Studio::new(RoomId([8; 16]), false);
        assert!(pair().0.restore(&left).is_err());
        fresh.restore(&left).unwrap();
        peer.restore(&right).unwrap();
        let id = Some(fresh.snapshot().unwrap().instance);
        let consent = peer.local(Request::Approve, id).unwrap();
        let again = checkpoint(peer).unwrap();
        let mut next = Studio::new(RoomId([9; 16]), true);
        next.restore(&again).unwrap();
        let review = next.snapshot().unwrap();
        assert_ne!(Some(review.instance), id);
        assert_eq!(review.phase, Phase::Recovery);
        assert!(next.local(Request::Sync, Some(review.instance)).is_err());
        fresh.local(Request::Stop, id).unwrap();
        fresh.remote(consent).unwrap();
        assert!(fresh.restore(&left).is_err());
        assert!(fresh.snapshot().is_none());
        assert!(checkpoint(fresh).is_none());
    }

    #[test]
    fn only_receiver_can_approve_the_exact_pending_package() {
        let (mut a, mut b) = pair();
        let offer = share(&mut a);
        let id = Some(offer.instance.0);
        assert!(handles(&offer));
        assert!(offer.app == AppId(Sha256::digest(b"iarsee.studio.v1").into()));
        b.remote(offer.clone()).unwrap();
        let sent = a.snapshot().unwrap();
        let review = b.snapshot().unwrap();
        let digest: [u8; 32] =
            Sha256::digest(iarsee_studio::export(&bundled_project()).unwrap()).into();
        assert_eq!(sent.digest, digest);
        assert_eq!(sent.phase, Phase::Offered);
        assert_eq!(
            review,
            Snapshot {
                phase: Phase::Review,
                ..sent.clone()
            }
        );
        assert!(sent.view.is_none());
        assert!(a.local(Request::Approve, id).is_err());
        assert!(b.local(Request::Approve, None).is_err());
        assert!(b.local(Request::Approve, Some([0; 16])).is_err());
        for side in [&mut a, &mut b] {
            assert!(side.local(increment(), id).is_err());
            assert!(side.local(Request::Share(bundled_project()), None).is_err());
            let mut premature = offer.clone();
            premature.data = vec![b'I', 1, 1];
            assert!(side.remote(premature).is_err());
        }
        assert_eq!(b.snapshot(), Some(review));
        let approval = b.local(Request::Approve, id).unwrap();
        let mut wrong = approval.clone();
        wrong.data[1] ^= 1;
        assert!(a.remote(wrong).is_err());
        assert_eq!(a.snapshot(), Some(sent));
        a.remote(approval.clone()).unwrap();
        b.remote(a.local(increment(), id).unwrap()).unwrap();
        a.remote(approval).unwrap();
        b.remote(offer).unwrap();
        assert_eq!(a.snapshot(), b.snapshot());
        let active = a.snapshot().unwrap();
        assert_eq!(active.phase, Phase::Active);
        assert_eq!(active.progress, [1, 0]);
        assert!(active.view.is_some());
    }

    #[test]
    fn offers_are_bound_to_room_role_app_and_content() {
        let (mut a, mut b) = pair();
        let offer = share(&mut a);
        let mut other = Studio::new(RoomId([9; 16]), false);
        assert!(other.remote(offer.clone()).is_err());
        assert!(a.remote(offer.clone()).is_err());
        let mut wrong = offer.clone();
        wrong.app = AppId([0; 32]);
        assert!(!handles(&wrong));
        assert!(b.remote(wrong).is_err());
        let mut changed = offer.clone();
        let index = changed
            .data
            .windows(6)
            .position(|s| s == b"Cheers")
            .unwrap();
        changed.data[index] = b'c';
        assert!(b.remote(changed).is_err());
        for data in [vec![], vec![b'O'; 16], vec![b'O'; MAX_DATA + 1]] {
            assert!(
                b.remote(Operation {
                    data,
                    ..offer.clone()
                })
                .is_err()
            );
        }
        assert!(b.snapshot().is_none());
        b.remote(offer).unwrap();
        assert_eq!(b.snapshot().unwrap().project, bundled_project());
    }

    #[test]
    fn compact_offer_fits_exactly_and_one_more_byte_fails_before_sharing() {
        let (mut a, mut b) = pair();
        let mut project = bundled_project();
        project.controls = (0..12)
            .map(|i| Control::Text {
                id: format!("text{i}"),
                label: "x".into(),
            })
            .collect();
        let mut padding = MAX_DATA - 17 - serde_json::to_vec(&project).unwrap().len();
        for control in &mut project.controls {
            let Control::Text { label, .. } = control else {
                unreachable!()
            };
            let n = padding.min(158);
            label.push_str(&"x".repeat(n));
            padding -= n;
        }
        assert_eq!(padding, 0);
        let mut oversized = project.clone();
        oversized.title.push('!');
        assert!(iarsee_studio::export(&oversized).is_ok());
        assert!(a.local(Request::Share(oversized), None).is_err());
        let mut invalid = project.clone();
        invalid.version = 1;
        assert!(a.local(Request::Share(invalid), None).is_err());
        assert!(a.snapshot().is_none());
        let offer = a.local(Request::Share(project.clone()), None).unwrap();
        assert_eq!(offer.data.len(), MAX_DATA);
        b.remote(offer).unwrap();
        assert_eq!(b.snapshot().unwrap().project, project);
    }

    #[test]
    fn creator_wins_crossed_offers_even_if_withdrawn_before_delivery() {
        for withdraw in [false, true] {
            let (mut a, mut b) = pair();
            let winner = share(&mut a);
            let loser = share(&mut b);
            let id = Some(winner.instance.0);
            assert_ne!(winner.instance.0, loser.instance.0);
            let stop = withdraw.then(|| a.local(Request::Stop, id).unwrap());
            a.remote(loser.clone()).unwrap();
            b.remote(winner).unwrap();
            assert_eq!(b.snapshot().unwrap().phase, Phase::Review);
            assert!(b.local(Request::Stop, Some(loser.instance.0)).is_err());
            if let Some(stop) = stop {
                b.remote(stop).unwrap();
            } else {
                assert_eq!(a.snapshot().unwrap().phase, Phase::Offered);
                a.remote(b.local(Request::Stop, id).unwrap()).unwrap();
            }
            a.remote(loser).unwrap();
            assert!(a.snapshot().is_none() && b.snapshot().is_none());
            let fresh = share(&mut b);
            a.remote(fresh).unwrap();
            assert_eq!(a.snapshot().unwrap().phase, Phase::Review);
        }
    }

    #[test]
    fn stop_retires_crossed_approval_edits_and_stale_local_commands() {
        let (mut a, mut b) = pair();
        let offer = share(&mut a);
        let old = Some(offer.instance.0);
        b.remote(offer.clone()).unwrap();
        let approval = b.local(Request::Approve, old).unwrap();
        let edit = b.local(increment(), old).unwrap();
        let stop = a.local(Request::Stop, old).unwrap();
        b.remote(stop.clone()).unwrap();
        b.remote(offer).unwrap();
        assert!(a.snapshot().is_none() && b.snapshot().is_none());
        let fresh = share(&mut a);
        let id = Some(fresh.instance.0);
        assert_ne!(old, id);
        b.remote(fresh).unwrap();
        a.remote(approval).unwrap();
        assert_eq!(a.snapshot().unwrap().phase, Phase::Offered);
        assert!(b.local(Request::Approve, old).is_err());
        a.remote(b.local(Request::Approve, id).unwrap()).unwrap();
        a.remote(edit).unwrap();
        b.remote(stop).unwrap();
        assert!(b.local(increment(), old).is_err());
        assert!(a.local(Request::Stop, old).is_err());
        assert_eq!(a.snapshot(), b.snapshot());
        assert_eq!(a.snapshot().unwrap().progress, [0; 2]);
        a.remote(b.local(Request::Stop, id).unwrap()).unwrap();
        assert!(a.snapshot().is_none() && b.snapshot().is_none());
    }

    #[test]
    fn edits_use_channel_roles_and_independent_bounded_sequences() {
        let (mut a, mut b) = pair();
        let offer = share(&mut b);
        let id = Some(offer.instance.0);
        a.remote(offer).unwrap();
        b.remote(a.local(Request::Approve, id).unwrap()).unwrap();
        let vote = |option| Request::Edit(Edit::Vote { control: 2, option });
        assert!(a.local(vote(usize::MAX), id).is_err());
        let left = a.local(vote(0), id).unwrap();
        let right = b.local(vote(1), id).unwrap();
        let mut extra = left.clone();
        extra.data.push(1);
        assert!(b.remote(extra).is_err());
        let mut gap = left.clone();
        gap.data[1] = 2;
        assert!(b.remote(gap).is_err());
        assert_eq!(b.snapshot().unwrap().progress, [0, 1]);
        a.remote(right).unwrap();
        b.remote(left.clone()).unwrap();
        b.remote(left).unwrap();
        assert_eq!(a.snapshot(), b.snapshot());
        assert_eq!(a.snapshot().unwrap().progress, [1, 1]);
        for _ in 1..50 {
            b.remote(a.local(increment(), id).unwrap()).unwrap();
        }
        assert!(a.local(increment(), id).is_err());
        a.remote(b.local(increment(), id).unwrap()).unwrap();
        assert_eq!(a.snapshot(), b.snapshot());
        assert_eq!(b.snapshot().unwrap().progress, [50, 2]);
    }
}
