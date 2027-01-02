//! One mailbox operation per mutually authenticated loopback invitation.
use crate::{
    mls::{Envelope, Pin},
    queue::{Broker, MAX_ITEM_BYTES, Status},
};
#[cfg(test)]
use iarsee_direct::{Device, fingerprint, join};
use iarsee_direct::{Host, inspect};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

const LISTEN_LIMIT: Duration = Duration::from_secs(30);
const IO_LIMIT: Duration = Duration::from_secs(10);
const SERVICE: &[u8; 13] = b"IARSEE-MBOX\x01S";
const CLIENT: &[u8; 13] = b"IARSEE-MBOX\x01C";
// JSON byte arrays need at most four characters per byte, plus field names and ID.
const MAX_FRAME: usize = MAX_ITEM_BYTES * 4 + 256;
const INVITATION: &str = "Invalid mailbox invitation or device.";
const INVALID: &str = "Invalid or incompatible mailbox exchange.";
const INTERRUPTED: &str = "Mailbox exchange interrupted.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Request {
    Put(Envelope),
    Peek,
    Ack(u64),
    Health,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Reply {
    Stored,
    AlreadyPending,
    Head(Option<Envelope>),
    Acknowledged,
    Health { pending: usize, bytes: usize },
    Rejected,
}

fn local_pins(invite: &str) -> Result<([u8; 32], [u8; 32]), &'static str> {
    let (address, service, guest) = inspect(invite).map_err(|_| INVITATION)?;
    if !address.ip().is_loopback() || service == guest {
        return Err(INVITATION);
    }
    Ok((service, guest))
}

async fn confirm(
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
    ours: &[u8; SERVICE.len()],
    expected: &[u8; SERVICE.len()],
) -> Result<(), &'static str> {
    io.write_all(ours).await.map_err(|_| INTERRUPTED)?;
    io.flush().await.map_err(|_| INTERRUPTED)?;
    let mut peer = [0; SERVICE.len()];
    io.read_exact(&mut peer).await.map_err(|_| INTERRUPTED)?;
    if &peer != expected {
        return Err(INVALID);
    }
    Ok(())
}

// Each TLS 1.3 peer half-closes after its sole frame. Require the end of the
// stream before dispatch so a second request cannot ride the same invitation.
async fn send(
    io: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> Result<(), &'static str> {
    let mut frame = vec![0; MAX_FRAME];
    let mut remaining = frame.as_mut_slice();
    serde_json::to_writer(&mut remaining, value).map_err(|_| INVALID)?;
    let len = MAX_FRAME - remaining.len();
    io.write_u32(len as u32).await.map_err(|_| INTERRUPTED)?;
    io.write_all(&frame[..len]).await.map_err(|_| INTERRUPTED)?;
    io.shutdown().await.map_err(|_| INTERRUPTED)
}

async fn receive<T: DeserializeOwned>(
    io: &mut (impl AsyncRead + Unpin),
) -> Result<T, &'static str> {
    let len = io.read_u32().await.map_err(|_| INTERRUPTED)? as usize;
    if !(1..=MAX_FRAME).contains(&len) {
        return Err(INVALID);
    }
    let mut frame = vec![0; len];
    io.read_exact(&mut frame).await.map_err(|_| INTERRUPTED)?;
    if io.read(&mut [0]).await.map_err(|_| INTERRUPTED)? != 0 {
        return Err(INVALID);
    }
    serde_json::from_slice(&frame).map_err(|_| INVALID)
}

fn dispatch(
    broker: &mut Broker,
    authorized: &Pin,
    request: Request,
) -> Result<Reply, &'static str> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| INTERRUPTED)?
        .as_secs();
    let caller = authorized.bound_caller();
    match request {
        Request::Put(envelope) => broker
            .put(caller, now, &envelope)
            .map(|status| match status {
                Status::Stored => Reply::Stored,
                Status::AlreadyPending => Reply::AlreadyPending,
            }),
        Request::Peek => broker.peek(caller, now).map(Reply::Head),
        Request::Ack(id) => broker.ack(caller, now, id).map(|()| Reply::Acknowledged),
        Request::Health => broker
            .health(now)
            .map(|(pending, bytes)| Reply::Health { pending, bytes }),
    }
}

/// The operator must bind `host` to the exact device card mapped to `authorized`.
pub(crate) async fn serve(
    host: Host,
    broker: &mut Broker,
    authorized: &Pin,
) -> Result<(), &'static str> {
    local_pins(&host.invitation())?;
    let mut io = timeout(LISTEN_LIMIT, host.accept())
        .await
        .map_err(|_| INTERRUPTED)?
        .map_err(|_| INTERRUPTED)?;
    let request = timeout(IO_LIMIT, async {
        confirm(&mut io, SERVICE, CLIENT).await?;
        receive(&mut io).await
    })
    .await
    .map_err(|_| INTERRUPTED)??;

    // This one-shot service borrows the broker; a detached worker cannot own it.
    let reply = dispatch(broker, authorized, request).unwrap_or(Reply::Rejected);
    timeout(IO_LIMIT, send(&mut io, &reply))
        .await
        .map_err(|_| INTERRUPTED)?
}

#[cfg(test)]
pub(crate) async fn call(
    device: &Device,
    service_card: &str,
    invite: &str,
    request: Request,
) -> Result<Reply, &'static str> {
    let pins = local_pins(invite)?;
    let service = fingerprint(service_card).map_err(|_| INVITATION)?;
    if pins != (service, device.fingerprint()) {
        return Err(INVITATION);
    }
    timeout(IO_LIMIT, async {
        let mut io = join(device, invite).await.map_err(|_| INTERRUPTED)?;
        confirm(&mut io, CLIENT, SERVICE).await?;
        send(&mut io, &request).await?;
        let reply = receive(&mut io).await?;
        match (&request, &reply) {
            (Request::Put(_), Reply::Stored | Reply::AlreadyPending)
            | (Request::Peek, Reply::Head(_))
            | (Request::Ack(_), Reply::Acknowledged)
            | (Request::Health, Reply::Health { .. })
            | (_, Reply::Rejected) => Ok(reply),
            _ => Err(INVALID),
        }
    })
    .await
    .map_err(|_| INTERRUPTED)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn client_can_read_reply_after_finishing_request() {
        let (mut client, mut service) = duplex(128);
        let (a, b) = tokio::join!(
            confirm(&mut client, CLIENT, SERVICE),
            confirm(&mut service, SERVICE, CLIENT)
        );
        a.unwrap();
        b.unwrap();
        send(&mut client, &Request::Ack(42)).await.unwrap();
        assert!(matches!(receive(&mut service).await, Ok(Request::Ack(42))));
        send(&mut service, &Reply::Acknowledged).await.unwrap();
        assert!(matches!(
            receive(&mut client).await,
            Ok(Reply::Acknowledged)
        ));
    }

    #[tokio::test]
    async fn wrong_role_or_version_fails_before_request() {
        for marker in [CLIENT, b"IARSEE-MBOX\x02S"] {
            let (mut client, mut peer) = duplex(64);
            peer.write_all(marker).await.unwrap();
            assert_eq!(confirm(&mut client, CLIENT, SERVICE).await, Err(INVALID));
        }
    }

    #[tokio::test]
    async fn reject_invalid_lengths_extra_frames_and_claimed_caller() {
        for len in [0, MAX_FRAME as u32 + 1, u32::MAX] {
            let bytes = len.to_be_bytes();
            assert!(matches!(
                receive::<Request>(&mut &bytes[..]).await,
                Err(INVALID)
            ));
        }
        let mut frame = Vec::new();
        send(&mut frame, &Request::Peek).await.unwrap();
        frame.extend_from_within(..);
        assert!(matches!(
            receive::<Request>(&mut &frame[..]).await,
            Err(INVALID)
        ));
        let claimed = br#"{"Put":{"id":1,"welcome":[1],"message":[2],"caller":"sender"}}"#;
        let mut bytes = (claimed.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(claimed);
        assert!(matches!(
            receive::<Request>(&mut &bytes[..]).await,
            Err(INVALID)
        ));
    }

    #[tokio::test]
    async fn largest_envelope_fits_and_oversized_output_writes_nothing() {
        let envelope = Envelope {
            id: u64::MAX,
            welcome: vec![255; MAX_ITEM_BYTES - 1].into(),
            message: vec![255].into(),
        };
        let mut bytes = Vec::new();
        send(&mut bytes, &Reply::Head(Some(envelope.clone())))
            .await
            .unwrap();
        assert!(matches!(
            receive::<Reply>(&mut &bytes[..]).await,
            Ok(Reply::Head(Some(item))) if item == envelope
        ));
        bytes.clear();
        assert_eq!(
            send(&mut bytes, &vec![255u8; MAX_FRAME]).await,
            Err(INVALID)
        );
        assert!(bytes.is_empty());
    }
}
