//! Explicit, pinned loopback requests. Each operation needs a fresh invitation.
use crate::{
    mls::Envelope,
    queue::{MAX_BYTES, MAX_ITEM_BYTES, MAX_ITEMS, valid_size},
    transport::{Reply, Request, call},
};
use iarsee_direct::{Device, fingerprint};
use std::path::Path;

use crate::{mls, receipt};
pub use crate::{mls::Pin, receipt::Failure};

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
pub struct Pending<'a>(Envelope, Client<'a>);

/// Volatile MLS identity. Persistent private KeyPackage recovery is not
/// available through this API. Losing this value requires new provisioning.
pub struct Recipient(pub(crate) mls::Device);

impl Recipient {
    pub fn generate(label: &str) -> Result<Self, Failure> {
        if label.is_empty() || label.len() > 255 || label.chars().any(char::is_control) {
            return Err(Failure::Invalid);
        }
        mls::Device::generate(label)
            .map(Self)
            .map_err(|_| Failure::NeedsNewSession)
    }

    pub fn pin(&self) -> Pin {
        self.0.pin()
    }

    /// Blocking, explicit first setup. Use a fresh private path and key
    /// under exclusive host control, after verifying the sender separately.
    pub fn provision(&self, path: &Path, key: &[u8; 32], sender: &Pin) -> Result<(), Failure> {
        receipt::provision(path, key, sender, &self.pin())
    }

    pub fn publish(self) -> Result<(Published, Vec<u8>), Failure> {
        let package = self.0.publish().map_err(|_| Failure::NeedsNewSession)?;
        Ok((Published(self.0), package))
    }
}

pub struct Published(mls::Device);

/// Blocking local read. Never opens the network or resumes interrupted MLS.
pub fn read_accepted(
    path: &Path,
    key: &[u8; 32],
    sender: &Pin,
    recipient: &Pin,
    id: u64,
) -> Result<zeroize::Zeroizing<Vec<u8>>, Failure> {
    receipt::accepted(path, key, sender, recipient, id)
}

/// Carries the original service and local TLS identity. No public constructor,
/// cloning, serialization or caller-selected message ID.
#[must_use]
pub struct Acknowledgement<'a> {
    client: Client<'a>,
    id: u64,
}

impl Acknowledgement<'_> {
    pub async fn send(self, invite: &str) -> Result<(), &'static str> {
        match call(
            self.client.device,
            self.client.service,
            invite,
            Request::Ack(self.id),
        )
        .await?
        {
            Reply::Acknowledged => Ok(()),
            Reply::Rejected => Err(REFUSED),
            _ => Err(INVALID),
        }
    }
}

impl<'a> Pending<'a> {
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn bytes(&self) -> usize {
        self.0.size()
    }

    /// Blocking. Require an independently provisioned inbox for these pins.
    /// No network operation occurs until the caller explicitly sends the ACK.
    pub fn accept(
        self,
        path: &Path,
        key: &[u8; 32],
        sender: &Pin,
        recipient: &Pin,
        publication: &Published,
    ) -> Result<Acknowledgement<'a>, Failure> {
        let receipt = receipt::accept_head(path, key, sender, recipient, &self.0, &publication.0)?;
        self.confirm(receipt, sender, recipient)
    }

    /// Blocking. Recover a matching prior receipt without opening MLS again.
    pub fn recover(
        self,
        path: &Path,
        key: &[u8; 32],
        sender: &Pin,
        recipient: &Pin,
    ) -> Result<Option<Acknowledgement<'a>>, Failure> {
        receipt::reconcile(path, key, sender, recipient, Some(&self.0))?
            .map(|ack| self.confirm(ack, sender, recipient))
            .transpose()
    }

    fn confirm(
        self,
        ack: receipt::ConfirmedAck,
        sender: &Pin,
        recipient: &Pin,
    ) -> Result<Acknowledgement<'a>, Failure> {
        let id = ack.into_id(sender, recipient, &self.0)?;
        Ok(Acknowledgement { client: self.1, id })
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

    pub async fn peek(&self, invite: &str) -> Result<Option<Pending<'a>>, &'static str> {
        let wire = head(call(self.device, self.service, invite, Request::Peek).await?)?;
        Ok(wire.map(|wire| {
            Pending(
                wire,
                Client {
                    device: self.device,
                    service: self.service,
                },
            )
        }))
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

fn head(reply: Reply) -> Result<Option<Envelope>, &'static str> {
    match reply {
        Reply::Head(None) => Ok(None),
        Reply::Head(Some(wire)) if wire.id != 0 && valid_size(&wire) => Ok(Some(wire)),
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
