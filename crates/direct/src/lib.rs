//! Manual, mutually authenticated TLS connections for private IPv4 networks.
//! Cards and invitations must be exchanged over an authenticated channel.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    RootCertStore,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::Instant,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const MAX_INPUT: usize = 8192;
const LIFETIME: u64 = 120;
const NAME: &str = "iarsee-direct.invalid";

#[derive(Debug)]
pub struct Error(&'static str);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

#[derive(Clone)]
pub struct Device {
    cert: Vec<u8>,
    key: Arc<Vec<u8>>,
}
impl Device {
    pub fn generate() -> Result<Self, Error> {
        let generated = rcgen::generate_simple_self_signed(vec![NAME.into()])
            .map_err(|_| Error("certificate generation failed"))?;
        Ok(Self {
            cert: generated.cert.der().to_vec(),
            key: Arc::new(generated.signing_key.serialize_der()),
        })
    }
    pub fn card(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.cert)
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        digest(&self.cert)
    }
    fn key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.as_ref().clone()).into()
    }
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 length")
}
fn card_bytes(card: &str) -> Result<Vec<u8>, Error> {
    if card.is_empty() || card.len() > MAX_INPUT {
        return Err(Error("invalid card"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(card)
        .map_err(|_| Error("invalid card"))?;
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(bytes.clone()))
        .map_err(|_| Error("invalid card"))?;
    Ok(bytes)
}
pub fn fingerprint(card: &str) -> Result<[u8; 32], Error> {
    Ok(digest(&card_bytes(card)?))
}
fn roots(cert: Vec<u8>) -> Result<RootCertStore, Error> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(cert))
        .map_err(|_| Error("invalid certificate"))?;
    Ok(roots)
}
fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback() || ip.is_link_local()
}
fn now() -> Result<u64, Error> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error("invalid clock"))?
        .as_secs())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    version: u8,
    address: SocketAddrV4,
    cert: String,
    guest: [u8; 32],
    expires: u64,
}
fn decode(invite: &str) -> Result<(Invitation, Vec<u8>), Error> {
    if invite.len() > MAX_INPUT {
        return Err(Error("invalid invitation"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(invite)
        .map_err(|_| Error("invalid invitation"))?;
    let value: Invitation =
        serde_json::from_slice(&bytes).map_err(|_| Error("invalid invitation"))?;
    if value.version != 1 || !local(*value.address.ip()) || value.address.port() == 0 {
        return Err(Error("invalid invitation"));
    }
    let clock = now()?;
    if value.expires <= clock || value.expires > clock.saturating_add(LIFETIME) {
        return Err(Error("expired or invalid invitation"));
    }
    let cert = card_bytes(&value.cert)?;
    Ok((value, cert))
}
pub fn inspect(invite: &str) -> Result<(SocketAddr, [u8; 32], [u8; 32]), Error> {
    let (v, cert) = decode(invite)?;
    Ok((v.address.into(), digest(&cert), v.guest))
}

pub struct Host {
    listener: TcpListener,
    config: Arc<rustls::ServerConfig>,
    guest: Vec<u8>,
    invitation: String,
    deadline: Instant,
}
impl Host {
    pub async fn bind(device: &Device, address: Ipv4Addr, guest_card: &str) -> Result<Self, Error> {
        if !local(address) {
            return Err(Error("address must be private IPv4 or loopback"));
        }
        let guest = card_bytes(guest_card)?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots(guest.clone())?),
            provider.clone(),
        )
        .build()
        .map_err(|_| Error("TLS configuration failed"))?;
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error("TLS configuration failed"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from(device.cert.clone())],
                device.key(),
            )
            .map_err(|_| Error("TLS configuration failed"))?;
        let listener = TcpListener::bind(SocketAddrV4::new(address, 0))
            .await
            .map_err(|_| Error("bind failed"))?;
        let endpoint = match listener.local_addr().map_err(|_| Error("bind failed"))? {
            SocketAddr::V4(a) => a,
            _ => return Err(Error("invalid address")),
        };
        let value = Invitation {
            version: 1,
            address: endpoint,
            cert: device.card(),
            guest: digest(&guest),
            expires: now()?.saturating_add(LIFETIME),
        };
        let invitation = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&value).map_err(|_| Error("invitation failed"))?);
        if invitation.len() > MAX_INPUT {
            return Err(Error("invitation too large"));
        }
        Ok(Self {
            listener,
            config: Arc::new(config),
            guest,
            invitation,
            deadline: Instant::now() + Duration::from_secs(LIFETIME),
        })
    }
    pub fn invitation(&self) -> String {
        self.invitation.clone()
    }
    pub async fn accept(self) -> Result<Channel, Error> {
        let task = async {
            let (socket, _) = self
                .listener
                .accept()
                .await
                .map_err(|_| Error("accept failed"))?;
            let stream = TlsAcceptor::from(self.config)
                .accept(socket)
                .await
                .map_err(|_| Error("TLS authentication failed"))?;
            let peer = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|c| c.first())
                .ok_or(Error("peer certificate missing"))?;
            if peer.as_ref() != self.guest {
                return Err(Error("peer certificate mismatch"));
            }
            Ok(Channel(tokio_rustls::TlsStream::Server(stream)))
        };
        tokio::time::timeout_at(self.deadline, task)
            .await
            .map_err(|_| Error("invitation expired"))?
    }
}
pub async fn join(device: &Device, invite: &str) -> Result<Channel, Error> {
    let (v, cert) = decode(invite)?;
    if device.fingerprint() != v.guest {
        return Err(Error("invitation is for another device"));
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|_| Error("TLS configuration failed"))?
    .with_root_certificates(roots(cert.clone())?)
    .with_client_auth_cert(
        vec![CertificateDer::from(device.cert.clone())],
        device.key(),
    )
    .map_err(|_| Error("TLS configuration failed"))?;
    let remaining = v.expires.saturating_sub(now()?);
    tokio::time::timeout(Duration::from_secs(remaining), async {
        let socket = TcpStream::connect(v.address)
            .await
            .map_err(|_| Error("connect failed"))?;
        let stream = TlsConnector::from(Arc::new(config))
            .connect(
                ServerName::try_from(NAME).map_err(|_| Error("TLS configuration failed"))?,
                socket,
            )
            .await
            .map_err(|_| Error("TLS authentication failed"))?;
        let peer = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .ok_or(Error("peer certificate missing"))?;
        if peer.as_ref() != cert {
            return Err(Error("peer certificate mismatch"));
        }
        Ok(Channel(tokio_rustls::TlsStream::Client(stream)))
    })
    .await
    .map_err(|_| Error("invitation expired"))?
}

pub struct Channel(tokio_rustls::TlsStream<TcpStream>);
impl AsyncRead for Channel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
impl AsyncWrite for Channel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
