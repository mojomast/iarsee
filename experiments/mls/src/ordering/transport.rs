use super::service::Operation;
use super::*;
use iarsee_direct::{Channel, Host, fingerprint, inspect, join};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

struct CheckedReview<'a, T: ?Sized> {
    host: &'a mut T,
    view: &'a View,
}

impl<T: ReviewedAuthority + ?Sized> ReviewedAuthority for CheckedReview<'_, T> {
    fn reviewed(
        &mut self,
        group: &[u8],
        local: &Pin,
    ) -> Result<authority::ReviewedRecord<'_>, authority::Unconfirmed> {
        let record = self.host.reviewed(group, local)?;
        let facts = &record.current;
        if !self.view.matches_public_head(facts.head)
            || facts.approved.len() != self.view.members.len()
            || self
                .view
                .members
                .iter()
                .any(|(p, r, _)| !facts.approved.contains(&(p.0.clone(), *r)))
        {
            return Err(authority::Unconfirmed::Conflicting);
        }
        Ok(record)
    }
}

const REQUEST_LIMIT: usize = 256 * 1024;
const RESPONSE_LIMIT: usize = 3 * 1024 * 1024;
const PROTOCOL: &[u8; 8] = b"MLSORD01";
const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    group: Vec<u8>,
    local: Id,
    floor: u64,
    operation: Operation,
}

async fn send(channel: &mut Channel, value: &impl Serialize, limit: usize) -> Result<(), Error> {
    let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|_| Error::Invalid)?);
    if bytes.len() > limit {
        return Err(Error::Capacity);
    }
    channel
        .write_all(PROTOCOL)
        .await
        .map_err(|_| Error::Unavailable)?;
    channel
        .write_u32(bytes.len() as u32)
        .await
        .map_err(|_| Error::Unavailable)?;
    channel
        .write_all(&bytes)
        .await
        .map_err(|_| Error::Unavailable)?;
    channel.flush().await.map_err(|_| Error::Unavailable)
}

async fn receive<T: serde::de::DeserializeOwned>(
    channel: &mut Channel,
    limit: usize,
) -> Result<T, Error> {
    let mut tag = [0; 8];
    channel
        .read_exact(&mut tag)
        .await
        .map_err(|_| Error::Unavailable)?;
    if &tag != PROTOCOL {
        return Err(Error::Invalid);
    }
    let len = channel.read_u32().await.map_err(|_| Error::Unavailable)? as usize;
    if len > limit {
        return Err(Error::Capacity);
    }
    let mut bytes = Zeroizing::new(vec![0; len]);
    channel
        .read_exact(&mut bytes)
        .await
        .map_err(|_| Error::Unavailable)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

/// One fresh, mutually authenticated TLS connection per request.
pub struct Listener {
    host: Host,
    operator: Fingerprint,
    channel: Fingerprint,
}

impl Operator {
    pub async fn listen(
        &mut self,
        device: &Device,
        address: Ipv4Addr,
        card: &str,
    ) -> Result<Listener, Error> {
        let channel = fingerprint(card).map_err(|_| Error::WrongDevice)?;
        self.check_peer(device, channel)?;
        let host = Host::bind(device, address, card)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(Listener {
            host,
            operator: device.fingerprint(),
            channel,
        })
    }
}

impl Listener {
    pub fn invitation(&self) -> String {
        self.host.invitation()
    }

    /// Returns transport status. Policy refusals go to the authenticated client.
    pub async fn serve(self, service: &mut Operator) -> Result<(), Error> {
        let mut connection = self.host.accept().await.map_err(|_| Error::Unavailable)?;
        timeout(DEADLINE, async {
            let request: Request = receive(&mut connection, REQUEST_LIMIT).await?;
            let reply = service.execute(
                self.operator,
                self.channel,
                &request.group,
                request.local,
                request.floor,
                request.operation,
            );
            send(&mut connection, &reply, RESPONSE_LIMIT).await
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

/// `operator` and `floor` come from an independent pairing/high-water record,
/// never from the invitation or the checkpoint being reopened.
pub struct Client {
    device: Device,
    operator: Fingerprint,
    group: Vec<u8>,
    local: Id,
    floor: u64,
}

impl Client {
    pub fn new(
        device: Device,
        operator: Fingerprint,
        group: &[u8],
        local: Pin,
        floor: u64,
    ) -> Result<Self, Error> {
        if floor == 0 {
            return Err(Error::Rollback);
        }
        if !(1..=255).contains(&group.len()) {
            return Err(Error::WrongGroup);
        }
        if device.fingerprint() == operator {
            return Err(Error::WrongOperator);
        }
        Ok(Self {
            device,
            operator,
            group: group.to_vec(),
            local: Id(local),
            floor,
        })
    }

    pub fn generation(&self) -> u64 {
        self.floor
    }

    pub async fn current(&mut self, invite: &str) -> Result<Observation, Error> {
        self.call(invite, Operation::Current).await
    }

    pub async fn since(&mut self, invite: &str, base: &View) -> Result<Observation, Error> {
        self.call(invite, Operation::Since(base.clone())).await
    }

    pub async fn select(
        &mut self,
        invite: &str,
        base: &View,
        change: Proposal,
    ) -> Result<Observation, Error> {
        change.check_wire(base)?;
        self.call(invite, Operation::Select(base.clone(), change))
            .await
    }

    /// Publish only a newly committed and independently reviewed revision.
    pub async fn register(
        &mut self,
        invite: &str,
        base: &View,
        revision: u64,
    ) -> Result<Observation, Error> {
        self.call(invite, Operation::Register(base.clone(), revision))
            .await
    }

    /// Request live facts for this installation. No previously returned view
    /// can substitute for this round trip or for the local exact review.
    pub async fn reopen(
        &mut self,
        invite: &str,
        review: &mut (impl ReviewedAuthority + ?Sized),
        active: Roster,
        record: (u64, &[u8]),
    ) -> Result<Membership, ReopenError> {
        let live = self.current(invite).await.map_err(ReopenError::Ordering)?;
        if live.checkpoint != Some((record.0, live.current.revision)) {
            return Err(ReopenError::Ordering(Error::StaleRecord));
        }
        let mut checked = CheckedReview {
            host: review,
            view: &live.current,
        };
        authority::reconcile_reviewed(&mut checked, &self.group, &self.local.0, active, record)
            .map_err(ReopenError::Review)
    }

    async fn call(&mut self, invite: &str, operation: Operation) -> Result<Observation, Error> {
        if let Operation::Select(base, _) | Operation::Since(base) | Operation::Register(base, _) =
            &operation
        {
            if base.group != self.group {
                return Err(Error::WrongGroup);
            }
            base.validate()?;
        }
        let (_, host, guest) = inspect(invite).map_err(|_| Error::Unavailable)?;
        if host != self.operator {
            return Err(Error::WrongOperator);
        }
        if guest != self.device.fingerprint() {
            return Err(Error::WrongDevice);
        }
        let request = Request {
            group: self.group.clone(),
            local: self.local.clone(),
            floor: self.floor,
            operation,
        };
        let reply: Result<Observation, Error> = timeout(DEADLINE, async {
            let mut channel = join(&self.device, invite)
                .await
                .map_err(|_| Error::Unavailable)?;
            send(&mut channel, &request, REQUEST_LIMIT).await?;
            receive(&mut channel, RESPONSE_LIMIT).await
        })
        .await
        .map_err(|_| Error::Unavailable)??;
        let observation = reply?;
        if observation.generation < self.floor {
            return Err(Error::Rollback);
        }
        if observation.current.group != self.group {
            return Err(Error::WrongGroup);
        }
        observation.current.validate()?;
        let joined = observation.current.joined(&self.local)?;
        let steps = &observation.suffix;
        if steps.len() > RETENTION {
            return Err(Error::Capacity);
        }
        match &request.operation {
            Operation::Current => {
                if !steps.is_empty() || observation.outcome != Outcome::Observed {
                    return Err(Error::Invalid);
                }
            }
            Operation::Register(base, record) => {
                if !steps.is_empty()
                    || observation.outcome == Outcome::Observed
                    || &observation.current != base
                    || observation.checkpoint != Some((*record, base.revision))
                {
                    return Err(Error::Invalid);
                }
            }
            Operation::Since(base) | Operation::Select(base, _) => {
                if let Operation::Select(_, proposal) = &request.operation {
                    let first = steps.first().ok_or(Error::Invalid)?;
                    if first.actor != self.local
                        || &first.change != proposal
                        || observation.outcome == Outcome::Observed
                    {
                        return Err(Error::Conflict);
                    }
                } else if observation.outcome != Outcome::Observed {
                    return Err(Error::Invalid);
                }
                if base.joined(&self.local)? != joined {
                    return Err(Error::Rejoined);
                }
                let mut cursor = base.clone();
                for step in steps {
                    cursor = cursor.successor(step)?;
                }
                if cursor != observation.current {
                    return Err(Error::Conflict);
                }
            }
        }
        self.floor = observation.generation;
        Ok(observation)
    }
}
