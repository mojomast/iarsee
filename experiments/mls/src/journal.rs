//! Encrypted, single-worker handoff journal for desktop Recovery.
//!
//! Hold the installation lease across Service, Recovery and transport calls.
//! Use a dedicated path and random key, independent of the MLS vault. Create
//! only at provisioning, before the first send. Retain the exact checkpoint
//! outside both databases. Reopening never dispatches, decrypts MLS messages,
//! retries, clears slots or acknowledges delivery.
//!
//! `enqueue` requires authenticated transport evidence. `next_wire` marks
//! that exact envelope in progress before returning it once. Only use
//! `incoming`/`outgoing` with the corresponding registered Recovery output,
//! and `cleared` after successful registration of the matching clear command.
//! A later anchor alone cannot prove which command ran. After interruption,
//! use explicit Retry/Inbox or reconcile independently; never infer success.
//! A policy change with unfinished work blocks the journal.

use crate::{membership::Pin, ordering::View, recovery::Anchor};
use openmls::prelude::{ContentType, MlsMessageIn, ProtocolMessage, tls_codec::Deserialize as _};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

mod storage;
pub use storage::{Checkpoint, Journal, Retention};
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unverified,
    Conflict,
    Busy,
    Capacity,
    Storage,
    /// Stop using the handle. Reopen only against exact independent evidence.
    Uncertain,
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Author {
    identity: Vec<u8>,
    signing: [u8; 32],
}

impl From<&Pin> for Author {
    fn from(pin: &Pin) -> Self {
        Self {
            identity: pin.identity().to_vec(),
            signing: *pin.signing_key(),
        }
    }
}

/// Public routing data only. Equality includes the complete ordered policy.
/// Serialized scope alone conveys no authority.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    view: View,
    author: Author,
    id: u64,
}

impl Scope {
    pub fn new(view: &View, author: &Pin, id: u64) -> Result<Self> {
        if view.group_id().len() != 32 || id == 0 || view.role(author).is_none() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            view: view.clone(),
            author: author.into(),
            id,
        })
    }

    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn author(&self) -> Result<Pin> {
        Pin::new(&self.author.identity, &self.author.signing).map_err(|_| Error::Invalid)
    }

    // Header screening only. Recovery authenticates the sender and AAD.
    fn check_wire(&self, wire: &[u8]) -> Result<()> {
        if !(1..=32768).contains(&wire.len()) {
            return Err(Error::Invalid);
        }
        let msg = MlsMessageIn::tls_deserialize_exact(wire)
            .map_err(|_| Error::Invalid)?
            .try_into_protocol_message()
            .map_err(|_| Error::Invalid)?;
        if msg.content_type() != ContentType::Application
            || msg.group_id().as_slice() != self.view.group_id()
            || msg.epoch().as_u64() != self.view.epoch()
        {
            return Err(Error::Invalid);
        }
        let ProtocolMessage::PrivateMessage(private) = msg else {
            return Err(Error::Invalid);
        };
        let aad = private.aad();
        if aad.len() != 24
            || &aad[..8] != b"MLSAPP01"
            || aad[8..16] != self.view.revision().to_be_bytes()
            || aad[16..] != self.id.to_be_bytes()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Explicit local read of a committed handoff. Never treat a read as a
/// dispatch, a receipt, or permission to send under an obsolete policy.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub scope: Scope,
    pub wire: Vec<u8>,
    pub body: String,
}

impl Drop for Handoff {
    fn drop(&mut self) {
        self.body.zeroize();
        self.wire.zeroize();
    }
}

#[derive(Default)]
pub struct Mailbox {
    pub retry: Option<u64>,
    pub queued: bool,
    pub inbox: bool,
    /// Selected for MLS processing, but the vault witness has not advanced.
    /// Reconcile before attempting Retry/Inbox.
    pub unresolved: Option<Scope>,
    /// The handoff is durable but registered slot cleanup is unconfirmed.
    pub awaiting_clear: Option<Scope>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    item: Handoff,
    started: u64,
    recorded: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    local: Author,
    view: View,
    revision: u64,
    generation: u64,
    sent: u64,
    received: Vec<([u8; 32], u64)>,
    queued: Option<Handoff>,
    pending: Option<Pending>,
    history: Vec<Handoff>,
}

fn check_body(body: &str) -> Result<()> {
    if body.len() > 4096 || body.trim().is_empty() || body.chars().any(|c| {
        c.is_control() || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl State {
    fn start(&mut self, item: Handoff) -> Result<()> {
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if self.history.len() >= 24 {
            return Err(Error::Capacity);
        }
        self.pending = Some(Pending {
            item,
            started: self.revision,
            recorded: None,
        });
        Ok(())
    }

    fn record(&mut self, scope: Scope, wire: Option<&[u8]>, body: Option<&str>) -> Result<()> {
        let p = self.pending.as_mut().ok_or(Error::Conflict)?;
        if p.item.scope != scope || self.revision <= p.started {
            return Err(Error::Conflict);
        }
        let duplicate = p.recorded.is_some();
        match (wire, body) {
            (Some(bytes), None) if scope.author == self.local => {
                scope.check_wire(bytes)?;
                if duplicate && p.item.wire != bytes {
                    return Err(Error::Conflict);
                }
                if !duplicate {
                    p.item.wire.extend_from_slice(bytes);
                }
            }
            (None, Some(text)) if scope.author != self.local => {
                check_body(text)?;
                if duplicate && p.item.body != text {
                    return Err(Error::Conflict);
                }
                if !duplicate {
                    p.item.body.push_str(text);
                    self.received
                        .retain(|(key, _)| key != &scope.author.signing);
                    self.received.push((scope.author.signing, scope.id));
                }
            }
            _ => return Err(Error::Invalid),
        }
        p.recorded = Some(self.revision);
        Ok(())
    }
}

impl<R: Retention> Journal<R> {
    /// Map to Service::facts. The host separately checks current write authority.
    pub fn mailbox(&self, current: &Anchor) -> Result<Mailbox> {
        let state = self.read(current)?;
        let mut result = Mailbox::default();
        if let Some(p) = &state.pending {
            if p.started == state.revision {
                result.unresolved = Some(p.item.scope.clone());
            } else if p.item.scope.author == state.local {
                result.retry = Some(p.item.scope.id);
            } else {
                result.inbox = true;
            }
            if p.recorded.is_some() {
                result.awaiting_clear = Some(p.item.scope.clone());
            }
        } else {
            result.queued = state.queued.is_some();
        }
        Ok(result)
    }

    /// Explicit reconciliation only. Burn a reserved send ID or restore the
    /// exact receive cursor for a future user-initiated selection.
    pub fn cancel_unstarted(&mut self, current: &Anchor, scope: &Scope) -> Result<()> {
        if !self.retention.unstarted(current, scope) {
            return Err(Error::Unverified);
        }
        self.update(current, |state| {
            let p = state.pending.take().ok_or(Error::Conflict)?;
            if &p.item.scope != scope || p.started != state.revision || p.recorded.is_some() {
                return Err(Error::Conflict);
            }
            if scope.author != state.local {
                if state.queued.is_some() {
                    return Err(Error::Conflict);
                }
                state.queued = Some(p.item);
            }
            Ok(())
        })
    }

    pub fn reserve_send(&mut self, current: &Anchor, body: &str) -> Result<u64> {
        check_body(body)?;
        let local = self.local.clone();
        self.update(current, |state| {
            let id = state.sent.checked_add(1).ok_or(Error::Capacity)?;
            let scope = Scope::new(current.view(), &local, id)?;
            state.start(Handoff {
                scope,
                wire: vec![],
                body: body.to_owned(),
            })?;
            state.sent = id;
            Ok(id)
        })
    }

    /// One durable receive cursor. Reject duplicates, including already
    /// archived IDs. The transport must retain later entries until accepted.
    pub fn enqueue(&mut self, current: &Anchor, scope: &Scope, wire: &[u8]) -> Result<()> {
        let from = scope.author()?;
        if from == self.local || *scope != Scope::new(current.view(), &from, scope.id)? {
            return Err(Error::Invalid);
        }
        scope.check_wire(wire)?;
        if !self.retention.authenticated(current, scope, wire) {
            return Err(Error::Unverified);
        }
        self.update(current, |state| {
            if state.queued.is_some() || state.pending.is_some() {
                return Err(Error::Busy);
            }
            if state
                .received
                .iter()
                .any(|(key, n)| key == from.signing_key() && *n >= scope.id)
            {
                return Err(Error::Conflict);
            }
            state.queued = Some(Handoff {
                scope: scope.clone(),
                wire: wire.to_vec(),
                body: String::new(),
            });
            Ok(())
        })
    }

    pub fn next_wire(&mut self, current: &Anchor) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if self.read(current)?.queued.is_none() {
            return Ok(None);
        }
        self.update(current, |state| {
            let queued = state.queued.take().ok_or(Error::Conflict)?;
            let wire = Zeroizing::new(queued.wire.clone());
            state.start(queued)?;
            Ok(Some(wire))
        })
    }

    pub fn outgoing(&mut self, current: &Anchor, id: u64, wire: &[u8]) -> Result<()> {
        let scope = Scope::new(current.view(), &self.local, id)?;
        self.update(current, |state| state.record(scope, Some(wire), None))
    }

    pub fn incoming(&mut self, current: &Anchor, from: &Pin, id: u64, body: &str) -> Result<()> {
        let scope = Scope::new(current.view(), from, id)?;
        self.update(current, |state| state.record(scope, None, Some(body)))
    }

    /// Local MLS cleanup only. The corresponding handoff remains available.
    pub fn cleared(&mut self, current: &Anchor, from: &Pin, id: u64) -> Result<()> {
        let scope = Scope::new(current.view(), from, id)?;
        self.update(current, |state| {
            let pending = state.pending.take().ok_or(Error::Conflict)?;
            if pending.item.scope != scope || pending.recorded.is_none_or(|r| r >= state.revision) {
                return Err(Error::Conflict);
            }
            state.history.push(pending.item);
            Ok(())
        })
    }

    /// Explicit local inspection, including handoffs awaiting slot cleanup.
    pub fn scopes(&self, current: &Anchor) -> Result<Vec<Scope>> {
        let state = self.read(current)?;
        let mut scopes: Vec<_> = state.history.into_iter().map(|h| h.scope.clone()).collect();
        if let Some(p) = state.pending.filter(|p| p.recorded.is_some()) {
            scopes.push(p.item.scope.clone());
        }
        Ok(scopes)
    }

    pub fn handoff(&self, current: &Anchor, scope: &Scope) -> Result<Handoff> {
        let state = self.read(current)?;
        state
            .history
            .into_iter()
            .chain(
                state
                    .pending
                    .filter(|p| p.recorded.is_some())
                    .map(|p| p.item),
            )
            .find(|h| &h.scope == scope)
            .ok_or(Error::Conflict)
    }

    /// Explicit retention management after independent archival. Never called
    /// by slot cleanup. Keeps sender high-water marks and emits no receipt.
    pub fn archived(&mut self, current: &Anchor, scope: &Scope) -> Result<()> {
        self.update(current, |state| {
            let index = state
                .history
                .iter()
                .position(|h| &h.scope == scope)
                .ok_or(Error::Conflict)?;
            state.history.remove(index);
            Ok(())
        })
    }
}
