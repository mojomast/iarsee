//! Blocking custody calls stay on a single bounded setup lane. Replies own
//! the new worker until accepted by the original UI and desktop owner.
use super::{Panel, adapter::*, custody, handoff};
use irc_mailbox::persistent::Binding;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

pub(super) struct Public {
    pub local: Binding,
    pub peer: Option<Binding>,
    pub service: Option<String>,
}

impl Public {
    pub fn route(&self, owner: Pin) -> Option<Route> {
        handoff::route(
            owner,
            &self.local,
            self.peer.as_ref()?,
            self.service.as_deref()?,
        )
    }
    pub fn registration(&self) -> Option<String> {
        handoff::registration(&self.local, self.peer.as_ref()?)
    }
}

pub(super) enum Request {
    Create(Role),
    Local,
    Pair(Box<Public>),
    Open,
}

pub(super) enum Reply {
    Public(Box<Public>),
    Connected {
        host: Box<dyn Endpoint>,
        slot: handoff::Slot,
        setup: bool,
    },
    Failed,
}

fn run(owner: Pin, request: Request, stop: &AtomicBool) -> Option<Reply> {
    if stop.load(Ordering::Acquire) {
        return None;
    }
    let reviewed = match request {
        Request::Create(_) | Request::Local => {
            let local = if let Request::Create(role) = request {
                let label = match role {
                    Role::Sender => "Mailbox sender",
                    Role::Recipient => "Mailbox recipient",
                };
                let created = custody::create(owner, role, label).ok()?;
                if created.role != role || custody::local(owner).ok()? != created {
                    return None;
                }
                created
            } else {
                custody::local(owner).ok()?
            };
            if handoff::tls(&local.card)? == owner {
                return None;
            }
            handoff::mls(&local)?;
            return Some(Reply::Public(Box::new(Public {
                local,
                peer: None,
                service: None,
            })));
        }
        Request::Pair(public) => {
            let route = public.route(owner)?;
            let Public {
                local,
                peer,
                service,
            } = *public;
            let (peer, service) = (peer?, service?);
            if custody::local(owner).ok()? != local || stop.load(Ordering::Acquire) {
                return None;
            }
            custody::pair(owner, peer.clone(), service.clone()).ok()?;
            Some((route, local, peer, service))
        }
        Request::Open => None,
    };
    if stop.load(Ordering::Acquire) {
        return None;
    }
    let (profile, keys, host) = custody::open(owner).ok()?;
    if profile.route.desktop != owner
        || reviewed.is_some_and(|(route, local, peer, service)| {
            profile.route != route
                || profile.local != local
                || profile.peer != peer
                || profile.service != service
        })
    {
        return None;
    }
    let revision = host.retained(&profile)?;
    if revision == 0 || stop.load(Ordering::Acquire) {
        return None;
    }
    let mut panel = Panel::persistent(profile, Some(keys), host);
    Some(Reply::Connected {
        host: panel.host.take()?,
        slot: panel.slot,
        setup: revision == 1,
    })
}

pub(super) struct Pending {
    receiver: Receiver<Reply>,
    stop: Arc<AtomicBool>,
}

static BUSY: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}
impl Pending {
    pub fn start(owner: Pin, request: Request) -> Option<Self> {
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        let permit = Permit;
        let (send, receiver) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        std::thread::Builder::new()
            .name("mailbox-setup".into())
            .spawn(move || {
                let reply = run(owner, request, &cancelled).unwrap_or(Reply::Failed);
                drop(permit);
                if !cancelled.load(Ordering::Acquire) {
                    let _ = send.try_send(reply);
                }
            })
            .ok()?;
        Some(Self { receiver, stop })
    }
    pub fn check(&self) -> Option<Reply> {
        match self.receiver.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Reply::Failed),
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
