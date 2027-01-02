//! Explicit, single-operation loopback service. Only the private operator
//! channel provisions the route. Client requests contain no role or pin.
use crate::{mls::Pin, queue::Broker, transport};
use iarsee_direct::{Device, Host, fingerprint};
use iarsee_private_store::Store;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    net::Ipv4Addr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const CONFIG_LIMIT: usize = 16 * 1024;
const INPUT: &str = "Use private pipes with separate keys and verified route data.";
const STORAGE: &str = "Protected mailbox unavailable. Preserve both databases and check the keys.";
const USAGE: &str =
    "mailbox init DIR | health DIR | serve DIR sender|recipient (private pipes required)";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    card: String,
    pin: Pin,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Route {
    version: u8,
    sender: Endpoint,
    recipient: Endpoint,
}

impl Route {
    fn parse(bytes: &[u8], service: &Device) -> Result<Self, &'static str> {
        if bytes.len() > CONFIG_LIMIT {
            return Err(INPUT);
        }
        let route: Route = serde_json::from_slice(bytes).map_err(|_| INPUT)?;
        let endpoints = route.validate()?;
        if endpoints.contains(&service.fingerprint()) {
            return Err(INPUT);
        }
        Ok(route)
    }

    fn validate(&self) -> Result<[[u8; 32]; 2], &'static str> {
        let from = fingerprint(&self.sender.card).map_err(|_| INPUT)?;
        let to = fingerprint(&self.recipient.card).map_err(|_| INPUT)?;
        let a = self.sender.pin.signing_key();
        let b = self.recipient.pin.signing_key();
        if self.version != 1 || from == to || a.len() != 32 || b.len() != 32 || a == b {
            return Err(INPUT);
        }
        Ok([from, to])
    }
}

/// Encode the public portion of `mailbox init` for a private operator pipe.
/// Callers must verify each TLS card and MLS pin together with its owner.
/// This only checks structure and distinct identities; it never opens a socket.
pub fn registration(
    sender_card: &str,
    sender_pin: Pin,
    recipient_card: &str,
    recipient_pin: Pin,
) -> Result<Vec<u8>, &'static str> {
    if sender_card.len().saturating_add(recipient_card.len()) > CONFIG_LIMIT {
        return Err(INPUT);
    }
    let route = Route {
        version: 1,
        sender: Endpoint {
            card: sender_card.into(),
            pin: sender_pin,
        },
        recipient: Endpoint {
            card: recipient_card.into(),
            pin: recipient_pin,
        },
    };
    route.validate()?;
    let mut bytes = vec![0; CONFIG_LIMIT];
    let mut remaining = bytes.as_mut_slice();
    serde_json::to_writer(&mut remaining, &route).map_err(|_| INPUT)?;
    let used = CONFIG_LIMIT - remaining.len();
    bytes.truncate(used);
    Ok(bytes)
}

fn output(line: &str) -> Result<(), &'static str> {
    let mut pipe = io::stdout().lock();
    writeln!(pipe, "{line}")
        .and_then(|_| pipe.flush())
        .map_err(|_| "Private output unavailable.")
}

fn now() -> Result<u64, &'static str> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Invalid clock.")?
        .as_secs())
}

fn reserve(path: &Path) -> Result<(), &'static str> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(|_| ()).map_err(|_| STORAGE)
}

pub(crate) async fn run(args: &[String]) -> Result<(), &'static str> {
    let (operation, directory, role) = match args {
        [op, dir] if matches!(op.as_str(), "init" | "health") => (op.as_str(), dir, None),
        [op, dir, role] if op == "serve" && matches!(role.as_str(), "sender" | "recipient") => {
            (op.as_str(), dir, Some(role.as_str()))
        }
        _ => return Err(USAGE),
    };
    let dir = Path::new(directory);
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        || io::stdin().is_terminal()
        || io::stdout().is_terminal()
    {
        return Err(INPUT);
    }
    let mut config_key = Zeroizing::new([0u8; 32]);
    let mut queue_key = Zeroizing::new([0u8; 32]);
    let mut supplied = Zeroizing::new(Vec::new());
    {
        let mut pipe = io::stdin().lock();
        pipe.read_exact(&mut *config_key).map_err(|_| INPUT)?;
        pipe.read_exact(&mut *queue_key).map_err(|_| INPUT)?;
        pipe.take(CONFIG_LIMIT as u64 + 1)
            .read_to_end(&mut supplied)
            .map_err(|_| INPUT)?;
    }
    if *config_key == *queue_key || *config_key == [0; 32] || *queue_key == [0; 32] {
        return Err(INPUT);
    }
    let config = dir.join("config.sqlite");
    let queue = dir.join("mailbox.sqlite");
    if operation == "init" {
        let identity = Device::generate().map_err(|_| STORAGE)?;
        let route = Route::parse(&supplied, &identity)?;
        // Never replace a partial initialization. Publish the public card
        // only after durable creation of both independently keyed stores.
        if config.try_exists().map_err(|_| STORAGE)? || queue.try_exists().map_err(|_| STORAGE)? {
            return Err(STORAGE);
        }
        reserve(&config)?;
        reserve(&queue)?;
        let mut store = Store::open(&config, *config_key).map_err(|_| STORAGE)?;
        let secret = identity.export();
        let mut record = Zeroizing::new(Vec::with_capacity(4 + secret.len() + supplied.len()));
        record.extend_from_slice(&(secret.len() as u32).to_be_bytes());
        record.extend_from_slice(&secret);
        record.extend_from_slice(&supplied);
        store.commit(0, &record).map_err(|_| STORAGE)?;
        Broker::create(
            Store::open(&queue, *queue_key).map_err(|_| STORAGE)?,
            route.sender.pin,
            route.recipient.pin,
            now()?,
        )?;
        return output(&identity.card());
    }
    if !supplied.is_empty() {
        return Err(INPUT);
    }
    for path in [&config, &queue] {
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            return Err(STORAGE);
        }
    }
    let store = Store::open_existing(&config, *config_key).map_err(|_| STORAGE)?;
    let (rev, bytes) = store.read().map_err(|_| STORAGE)?.ok_or(STORAGE)?;
    let bytes = Zeroizing::new(bytes);
    if rev != 1 {
        return Err(STORAGE);
    }
    let (len, data) = bytes.split_first_chunk::<4>().ok_or(STORAGE)?;
    let (key, json) = data
        .split_at_checked(u32::from_be_bytes(*len) as usize)
        .ok_or(STORAGE)?;
    let identity = Device::restore(key).map_err(|_| STORAGE)?;
    let route = Route::parse(json, &identity)?;
    let mut broker = Broker::open(
        Store::open_existing(&queue, *queue_key).map_err(|_| STORAGE)?,
        route.sender.pin.clone(),
        route.recipient.pin.clone(),
        now()?,
    )?;
    let endpoint = match role {
        None => {
            let (pending, bytes) = broker.health(now()?)?;
            return output(&format!("pending={pending} bytes={bytes}"));
        }
        Some("sender") => route.sender,
        Some("recipient") => route.recipient,
        _ => return Err(USAGE),
    };
    let host = Host::bind(&identity, Ipv4Addr::LOCALHOST, &endpoint.card)
        .await
        .map_err(|_| "Listener unavailable.")?;
    output(&host.invitation())?;
    transport::serve(host, &mut broker, &endpoint.pin).await
}
