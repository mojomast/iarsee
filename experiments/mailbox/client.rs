//! Explicit, pinned loopback requests. Each operation needs a fresh invitation.
use crate::{
    mls::Envelope,
    queue::{MAX_BYTES, MAX_ITEM_BYTES, MAX_ITEMS, valid_size},
    transport::{Reply, Request, call},
};
use iarsee_direct::{Device, fingerprint};

const INVALID: &str = "Invalid mailbox response.";
const REFUSED: &str = "Mailbox operation refused.";

/// No network activity on construction. The caller must independently verify
/// the service card before binding it to this local TLS identity.
pub struct Client<'a> {
    device: &'a Device,
    service: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Health {
    pub pending: usize,
    pub bytes: usize,
}

/// A service-reported head. It has not yet been authenticated by MLS.
/// No acknowledgement can be constructed from an ID or a head alone.
pub struct Pending(Envelope);

impl Pending {
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn bytes(&self) -> usize {
        self.0.size()
    }
}

impl<'a> Client<'a> {
    pub fn new(device: &'a Device, service: &'a str) -> Result<Self, &'static str> {
        if fingerprint(service).map_err(|_| INVALID)? == device.fingerprint() {
            return Err(INVALID);
        }
        Ok(Self { device, service })
    }

    pub async fn health(&self, invite: &str) -> Result<Health, &'static str> {
        health(call(self.device, self.service, invite, Request::Health).await?)
    }

    pub async fn peek(&self, invite: &str) -> Result<Option<Pending>, &'static str> {
        head(call(self.device, self.service, invite, Request::Peek).await?)
    }
}

fn health(reply: Reply) -> Result<Health, &'static str> {
    match reply {
        Reply::Health { pending, bytes }
            if pending <= MAX_ITEMS
                && bytes <= MAX_BYTES
                && (pending * 2..=pending * MAX_ITEM_BYTES).contains(&bytes) =>
        {
            Ok(Health { pending, bytes })
        }
        Reply::Rejected => Err(REFUSED),
        _ => Err(INVALID),
    }
}

fn head(reply: Reply) -> Result<Option<Pending>, &'static str> {
    match reply {
        Reply::Head(None) => Ok(None),
        Reply::Head(Some(wire)) if wire.id != 0 && valid_size(&wire) => Ok(Some(Pending(wire))),
        Reply::Rejected => Err(REFUSED),
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_inconsistent_counts_and_invalid_heads() {
        for (pending, bytes) in [(0, 1), (1, 0), (1, MAX_ITEM_BYTES + 1), (usize::MAX, 1)] {
            assert_eq!(health(Reply::Health { pending, bytes }), Err(INVALID));
        }
        for (id, size) in [(0, 1), (1, 0), (1, MAX_ITEM_BYTES)] {
            let wire = Envelope {
                id,
                welcome: vec![0; size].into(),
                message: vec![0].into(),
            };
            assert!(head(Reply::Head(Some(wire))).is_err());
        }
        assert!(head(Reply::Rejected).is_err());
        assert!(head(Reply::Head(None)).unwrap().is_none());
    }
}
