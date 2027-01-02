//! One ephemeral Studio instance per authenticated, ordered two-device room.
//! The room creator is actor 0 on both devices. No operation supplies an actor.
use iarsee_room_core::{AppId, InstanceId, Operation, RoomId};
pub use iarsee_studio::live::Edit;
use iarsee_studio::{Project, View, live::Live};
use sha2::{Digest, Sha256};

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
    Active(Box<Live>),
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
            State::Active(live) => Ok(live),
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
}

impl Studio {
    pub(crate) fn new(room: RoomId, creator: bool) -> Self {
        Self {
            room,
            creator,
            sent: 0,
            received: 0,
            current: None,
        }
    }

    pub(crate) fn snapshot(&self) -> Option<Snapshot> {
        let session = self.current.as_ref()?;
        let (phase, view, progress) = match &session.state {
            State::Offered => (Phase::Offered, None, [0; 2]),
            State::Review => (Phase::Review, None, [0; 2]),
            State::Active(live) => (Phase::Active, Some(live.view()), live.progress()),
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
                if !matches!(session.state, State::Review) {
                    return Err("Only a received Studio offer can be approved.".into());
                }
                session.state = State::Active(Box::new(Live::new(&session.project)?));
                let mut data = vec![b'A'];
                data.extend(session.digest);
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
                let index = |n| u8::try_from(n).map_err(|_| INVALID);
                let data = match &edit {
                    Edit::Increment { control } => vec![b'I', sequence, index(*control)?],
                    Edit::Vote { control, option } => {
                        vec![b'V', sequence, index(*control)?, index(*option)?]
                    }
                };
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
            [b'A', digest @ ..] if digest == session.digest => match session.state {
                State::Offered => {
                    session.state = State::Active(Box::new(Live::new(&session.project)?));
                }
                State::Review => return Err(INVALID.into()),
                State::Active(_) => {} // A repeated approval must never reset progress.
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
