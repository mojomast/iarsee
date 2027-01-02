//! One fresh invitation per operation. Only the private operator
//! channel provisions the route. Client requests contain no role or pin.
//!
//! `mailbox run DIR [--bind IPv4]` reopens a provisioned directory. Write
//! the two 32-byte keys (config then queue, no delimiter) to private stdin.
//! After `ready`, send newline-terminated `sender`, `recipient`, `health`
//! or `stop`. Drain private stdout continuously. Each role request emits
//! one invitation followed by `replied` or `interrupted`. Only the client's
//! authenticated reply establishes the operation result. Keep invitations
//! out of logs. Stop or EOF drains the current exchange and emits `stopped`.
use crate::{mls::Pin, queue::Broker, transport};
use iarsee_direct::{Device, Host, fingerprint};
use iarsee_private_store::Store;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, IsTerminal, Read, Write},
    net::{IpAddr, Ipv4Addr},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const CONFIG_LIMIT: usize = 16 * 1024;
const INPUT: &str = "Use private pipes with separate keys and verified route data.";
const STORAGE: &str = "Protected mailbox unavailable. Preserve both databases and check the keys.";
const USAGE: &str = "mailbox init DIR | health DIR | serve DIR sender|recipient | run DIR [--bind IPv4] (private pipes required)";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    card: String,
    pin: Pin,
}

#[derive(Deserialize, Serialize, PartialEq)]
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
    let (operation, directory, role, bind) = match args {
        [op, dir] if matches!(op.as_str(), "init" | "health" | "run") => {
            (op.as_str(), dir, None, Ipv4Addr::LOCALHOST)
        }
        [op, dir, role] if op == "serve" && matches!(role.as_str(), "sender" | "recipient") => {
            (op.as_str(), dir, Some(role.as_str()), Ipv4Addr::LOCALHOST)
        }
        [op, dir, flag, address] if op == "run" && flag == "--bind" => {
            let ip = address.parse::<Ipv4Addr>().map_err(|_| USAGE)?;
            if !Operator::allows_address(ip.into()) {
                return Err(USAGE);
            }
            (op.as_str(), dir, None, ip)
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
        if operation != "run" {
            pipe.take(CONFIG_LIMIT as u64 + 1)
                .read_to_end(&mut supplied)
                .map_err(|_| INPUT)?;
        }
    }
    if operation == "init" {
        return output(&Operator::provision(
            dir,
            &config_key,
            &queue_key,
            &supplied,
        )?);
    }
    if !supplied.is_empty() {
        return Err(INPUT);
    }
    // The original CLI uses the manager's private directory and key pair as
    // its binding. Embedded hosts must also supply the reviewed public route.
    let mut operator = Operator::load(dir, &config_key, &queue_key, None)?;
    drop(config_key);
    drop(queue_key);
    if operation == "run" {
        return supervise(&mut operator, bind).await;
    }
    let role = match role {
        None => {
            let crate::client::Health { pending, bytes } = operator.health()?;
            return output(&format!("pending={pending} bytes={bytes}"));
        }
        Some("sender") => Role::Sender,
        Some("recipient") => Role::Recipient,
        _ => return Err(USAGE),
    };
    let listener = operator.listen(role).await?;
    output(&listener.invitation())?;
    listener.serve().await
}

/// Private local CLI input only. Never parse a role from a remote connection.
/// A truncated command must not open a listener, even at EOF.
fn command(input: &mut impl BufRead) -> Result<Option<RoleCommand>, &'static str> {
    let mut line = Zeroizing::new(Vec::with_capacity(16));
    input
        .take(16)
        .read_until(b'\n', &mut line)
        .map_err(|_| INPUT)?;
    match line.as_slice() {
        b"" | b"stop\n" | b"stop\r\n" => Ok(None),
        b"health\n" | b"health\r\n" => Ok(Some(RoleCommand::Health)),
        b"sender\n" | b"sender\r\n" => Ok(Some(RoleCommand::Listen(Role::Sender))),
        b"recipient\n" | b"recipient\r\n" => Ok(Some(RoleCommand::Listen(Role::Recipient))),
        _ => Err(INPUT),
    }
}

enum RoleCommand {
    Listen(Role),
    Health,
}

/// Run on the CLI's dedicated thread. The manager drains stdout and issues
/// one command at a time. Stop/EOF drains the current bounded exchange first.
async fn supervise(operator: &mut Operator, bind: Ipv4Addr) -> Result<(), &'static str> {
    output("ready")?;
    loop {
        let next = command(&mut io::stdin().lock())?;
        match next {
            None => return output("stopped"),
            Some(RoleCommand::Health) => {
                let crate::client::Health { pending, bytes } = operator.health()?;
                output(&format!("pending={pending} bytes={bytes}"))?;
            }
            Some(RoleCommand::Listen(role)) => {
                let listener = operator.listen_on(role, bind).await?;
                output(&listener.invitation())?;
                // A reply may itself be a refusal. An interrupted exchange
                // might already have committed. Never automatically retry.
                output(if listener.serve().await.is_ok() {
                    "replied"
                } else {
                    "interrupted"
                })?;
            }
        }
    }
}

/// Local operator for one protected, directed queue. Construct and run it
/// on an isolated worker: opening and committing the stores can block.
pub struct Operator {
    identity: Device,
    route: Route,
    broker: Broker,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Sender,
    Recipient,
}

/// One explicit invitation. Dropping before `serve` closes the listener.
/// Once serving has begun, cancellation cannot guarantee a request was not
/// committed. Reconcile the exact head before taking another action.
#[must_use]
pub struct Listener<'a> {
    host: Host,
    broker: &'a mut Broker,
    authorized: &'a Pin,
}

impl Listener<'_> {
    pub fn invitation(&self) -> String {
        self.host.invitation()
    }

    pub async fn serve(self) -> Result<(), &'static str> {
        transport::serve(self.host, self.broker, self.authorized).await
    }
}

impl Operator {
    fn check(dir: &Path, config: &[u8; 32], queue: &[u8; 32]) -> Result<(), &'static str> {
        if config == queue
            || *config == [0; 32]
            || *queue == [0; 32]
            || !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        {
            return Err(INPUT);
        }
        Ok(())
    }

    /// First setup only, in a caller-controlled private directory. Keep the
    /// returned service card and reviewed registration independently of disk.
    pub fn provision(
        dir: &Path,
        config_key: &[u8; 32],
        queue_key: &[u8; 32],
        supplied: &[u8],
    ) -> Result<String, &'static str> {
        Self::check(dir, config_key, queue_key)?;
        let config = dir.join("config.sqlite");
        let queue = dir.join("mailbox.sqlite");
        let identity = Device::generate().map_err(|_| STORAGE)?;
        let route = Route::parse(supplied, &identity)?;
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
        record.extend_from_slice(supplied);
        store.commit(0, &record).map_err(|_| STORAGE)?;
        Broker::create(
            Store::open(&queue, *queue_key).map_err(|_| STORAGE)?,
            route.sender.pin,
            route.recipient.pin,
            now()?,
        )?;
        Ok(identity.card())
    }

    /// Verify both endpoints, both roles and the service before touching the
    /// queue. No repair, key regeneration or network activity on restart.
    pub fn open_existing(
        dir: &Path,
        config_key: &[u8; 32],
        queue_key: &[u8; 32],
        service_card: &str,
        registration: &[u8],
    ) -> Result<Self, &'static str> {
        Self::load(
            dir,
            config_key,
            queue_key,
            Some((service_card, registration)),
        )
    }

    fn load(
        dir: &Path,
        config_key: &[u8; 32],
        queue_key: &[u8; 32],
        reviewed: Option<(&str, &[u8])>,
    ) -> Result<Self, &'static str> {
        Self::check(dir, config_key, queue_key)?;
        let config = dir.join("config.sqlite");
        let queue = dir.join("mailbox.sqlite");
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
        if let Some((card, expected)) = reviewed
            && (fingerprint(card).map_err(|_| INPUT)? != identity.fingerprint()
                || Route::parse(expected, &identity)? != route)
        {
            return Err("Mailbox identity or route changed. Verify all endpoints again.");
        }
        let broker = Broker::open(
            Store::open_existing(&queue, *queue_key).map_err(|_| STORAGE)?,
            route.sender.pin.clone(),
            route.recipient.pin.clone(),
            now()?,
        )?;
        Ok(Self {
            identity,
            route,
            broker,
        })
    }

    /// Apply expiry and return queue totals. An empty queue is not a receipt.
    pub fn health(&mut self) -> Result<crate::client::Health, &'static str> {
        let (pending, bytes) = self.broker.health(now()?)?;
        Ok(crate::client::Health { pending, bytes })
    }

    /// Explicit loopback start. Only one invitation can borrow this operator.
    pub async fn listen(&mut self, role: Role) -> Result<Listener<'_>, &'static str> {
        self.listen_on(role, Ipv4Addr::LOCALHOST).await
    }

    /// Eligible mailbox addresses. Client hosts must additionally approve
    /// the exact private address and verify both invitation fingerprints.
    pub fn allows_address(ip: IpAddr) -> bool {
        matches!(ip, IpAddr::V4(v4) if v4.is_loopback() || v4.is_private())
    }

    /// Explicitly select one loopback or RFC1918 interface. The direct TLS
    /// host allocates a fresh port and invitation for this single exchange.
    pub async fn listen_on(
        &mut self,
        role: Role,
        bind: Ipv4Addr,
    ) -> Result<Listener<'_>, &'static str> {
        if !Self::allows_address(bind.into()) {
            return Err("Use loopback or an explicit private IPv4 address.");
        }
        let endpoint = match role {
            Role::Sender => &self.route.sender,
            Role::Recipient => &self.route.recipient,
        };
        let host = Host::bind(&self.identity, bind, &endpoint.card)
            .await
            .map_err(|_| "Listener unavailable.")?;
        Ok(Listener {
            host,
            broker: &mut self.broker,
            authorized: &endpoint.pin,
        })
    }
}
