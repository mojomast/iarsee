//! Shared apps v1: in-memory replicas of an authenticated, ordered host log.
//! Only the operation is app input. The host owns every identity, permission,
//! log position and checkpoint. This module has no transport or plugin wire.

pub mod poll;

pub const VERSION: u8 = 1;
pub type Id = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    pub room: Id,
    pub instance: Id,
    /// A locally registered app and schema identifier.
    pub package: &'static str,
}

/// The host must assign a different opaque pseudonym in every scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Participant {
    pub scope: Scope,
    pub pseudonym: Id,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read,
    Write,
    Revoked,
}

/// Host assertion. Advance the generation on each change, including regrant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    pub participant: Participant,
    pub generation: u64,
    pub permission: Permission,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedVersion,
    WrongScope,
    Unauthorized,
    StaleGrant,
    InvalidOperation,
    Capacity,
    InvalidRevision,
    Disconnected,
    CatchingUp,
    Revoked,
}

/// Implement in trusted local Rust. `Default` is revision zero. Keep state
/// and operations bounded, and compute each transition without side effects.
pub trait SharedApp: Default + Clone {
    const PACKAGE: &'static str;
    type Operation;

    fn transition(&self, author: Participant, op: &Self::Operation) -> Result<Self, Error>;
}

/// A proposed change. Creation confers no authority and changes no replica.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect<O> {
    pub version: u8,
    pub author: Participant,
    pub generation: u64,
    pub operation: O,
}

impl<O> Effect<O> {
    /// Check immediately before committing or retrying. Both the authenticated
    /// sender and its current grant must come from outside the proposed change.
    pub fn authorize(
        &self,
        scope: Scope,
        authenticated: Participant,
        current: Grant,
    ) -> Result<(), Error> {
        if self.version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if self.author.scope != scope || current.participant.scope != scope {
            return Err(Error::WrongScope);
        }
        if self.author != authenticated
            || authenticated != current.participant
            || current.permission != Permission::Write
        {
            return Err(Error::Unauthorized);
        }
        if self.generation == 0 || self.generation != current.generation {
            return Err(Error::StaleGrant);
        }
        Ok(())
    }
}

/// Inclusive range to request from the host, including the out-of-order entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    pub first: u64,
    pub through: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Live,
    Disconnected,
    CatchingUp(Gap),
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Applied,
    Duplicate,
    Gap(Gap),
}

/// A trusted prefix of one log. Contains no local permission or connection state.
pub struct Snapshot<A> {
    scope: Scope,
    revision: u64,
    state: A,
}

/// One local participant's view. Drop to close; call [`Self::revoke`] on any
/// local grant change before further access. A new grant requires a fresh open.
pub struct Replica<A> {
    local: Grant,
    connected: bool,
    revision: u64,
    head: u64,
    state: A,
}

impl<A: SharedApp> Replica<A> {
    /// `head` is the host's last committed revision (zero for a new instance).
    pub fn open(version: u8, local: Grant, head: u64) -> Result<Self, Error> {
        if version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if local.participant.scope.package != A::PACKAGE {
            return Err(Error::WrongScope);
        }
        if local.permission == Permission::Revoked || local.generation == 0 {
            return Err(Error::Unauthorized);
        }
        Ok(Self {
            local,
            connected: true,
            revision: 0,
            head,
            state: A::default(),
        })
    }

    pub fn participant(&self) -> Participant {
        self.local.participant
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn status(&self) -> Status {
        if self.local.permission == Permission::Revoked {
            Status::Revoked
        } else if !self.connected {
            Status::Disconnected
        } else if self.revision < self.head {
            Status::CatchingUp(Gap {
                first: self.revision + 1,
                through: self.head,
            })
        } else {
            Status::Live
        }
    }

    /// The last contiguous prefix remains readable offline and during replay.
    pub fn state(&self) -> Result<&A, Error> {
        if self.local.permission == Permission::Revoked {
            return Err(Error::Revoked);
        }
        Ok(&self.state)
    }

    pub fn disconnect(&mut self) {
        self.connected = false;
    }

    /// Rejoining requires confirmation of the same grant and a fresh log head.
    pub fn reconnect(&mut self, current: Grant, head: u64) -> Result<(), Error> {
        self.state()?;
        if current != self.local {
            self.revoke();
            return Err(Error::StaleGrant);
        }
        if head < self.head {
            return Err(Error::InvalidRevision);
        }
        self.connected = true;
        self.head = head;
        Ok(())
    }

    /// Terminal for this handle. The host must also cancel pending work and
    /// recheck grants on effects that have already left this replica.
    pub fn revoke(&mut self) {
        self.local.permission = Permission::Revoked;
        self.state = A::default();
        self.disconnect();
    }

    pub fn propose(&self, operation: A::Operation) -> Result<Effect<A::Operation>, Error> {
        match self.status() {
            Status::Revoked => return Err(Error::Revoked),
            Status::Disconnected => return Err(Error::Disconnected),
            Status::CatchingUp(_) => return Err(Error::CatchingUp),
            Status::Live => {}
        }
        if self.local.permission != Permission::Write {
            return Err(Error::Unauthorized);
        }
        self.state.transition(self.participant(), &operation)?;
        Ok(Effect {
            version: VERSION,
            author: self.participant(),
            generation: self.local.generation,
            operation,
        })
    }

    fn check_connected(&self) -> Result<(), Error> {
        self.state()?;
        if !self.connected {
            return Err(Error::Disconnected);
        }
        Ok(())
    }

    /// Apply only the next committed entry. The host guarantees exactly one
    /// immutable effect per positive revision in this scope. No gaps are buffered.
    pub fn receive(
        &mut self,
        revision: u64,
        effect: &Effect<A::Operation>,
        authenticated: Participant,
        current: Grant,
    ) -> Result<Delivery, Error> {
        self.check_connected()?;
        effect.authorize(self.participant().scope, authenticated, current)?;
        if revision == 0 {
            return Err(Error::InvalidRevision);
        }
        if revision <= self.revision {
            return Ok(Delivery::Duplicate);
        }
        let first = self.revision + 1;
        if revision > first {
            self.head = self.head.max(revision);
            return Ok(Delivery::Gap(Gap {
                first,
                through: self.head,
            }));
        }
        self.state = self.state.transition(authenticated, &effect.operation)?;
        self.revision = revision;
        self.head = self.head.max(revision);
        Ok(Delivery::Applied)
    }

    pub fn snapshot(&self) -> Result<Snapshot<A>, Error> {
        self.check_connected()?;
        Ok(Snapshot {
            scope: self.participant().scope,
            revision: self.revision,
            state: self.state.clone(),
        })
    }

    /// Use a host-authenticated checkpoint when history is unavailable or
    /// replay would require an expired grant. Never roll back or skip past head.
    pub fn recover(&mut self, snapshot: &Snapshot<A>) -> Result<(), Error> {
        self.check_connected()?;
        if snapshot.scope != self.participant().scope {
            return Err(Error::WrongScope);
        }
        if snapshot.revision <= self.revision || snapshot.revision > self.head {
            return Err(Error::InvalidRevision);
        }
        self.state = snapshot.state.clone();
        self.revision = snapshot.revision;
        Ok(())
    }
}
