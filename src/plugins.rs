//! Opt-in extensions. Guest code and file I/O stay off the UI thread.

mod apps;
mod launcher;
mod native;
pub(crate) mod packages;
pub mod peer;
mod snapshot;
pub(crate) mod wasm_worker;
pub use apps::Scope;
use apps::{App, AppStatus, Spec};

use crate::model::{Kind, Line};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
};
use tokio::sync::watch;
use wasmtime::{
    Config, Engine, Store, StoreLimits, StoreLimitsBuilder,
    component::{Component, Linker, TypedFunc},
};

const DEMO_NETWORK: &str = "iarsee Lab";
const QUEUE_SIZE: usize = 32;
const MAX_PACKAGES: usize = 16;
const MAX_RUNNING_APPS: usize = 8;
const MAX_DIRECTORY_ENTRIES: usize = 64;
const MAX_MANIFEST_BYTES: usize = 4 * 1024;
const MAX_COMPONENT_BYTES: usize = 256 * 1024;
const FUEL: u64 = 50_000;
const MAX_TEXT_BYTES: usize = 2048;
const MAX_NOTICE_CHARS: usize = 256;

/// Development only. Never restart changed code under an old grant.
pub fn watch_sources() -> Option<(notify::RecommendedWatcher, Receiver<()>)> {
    use notify::Watcher;
    if !std::env::args_os().any(|arg| arg == "--watch-plugins") {
        return None;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !event.kind.is_access()
            && event.paths.iter().any(|path| {
                native_component(path)
                    || path.extension().is_some_and(|ext| {
                        ["toml", "wat", "wasm", "exe", "key"]
                            .iter()
                            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
                    })
            })
        {
            let _ = tx.try_send(());
        }
    })
    .ok()?;
    let mut watched = false;
    for dir in crate::platform::plugin_dirs() {
        if dir.is_dir()
            && watcher
                .watch(&dir, notify::RecursiveMode::Recursive)
                .is_ok()
        {
            watched = true;
        }
    }
    watched.then_some((watcher, rx))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub publisher: Option<String>,
    pub title: String,
    pub actions: Vec<String>,
    pub enabled: bool,
    pub command: bool,
    pub panel: Vec<String>,
    pub app: Option<Spec>,
    pub scope: Option<Scope>,
    pub draft: Option<String>,
    /// Eligible v3 observations dropped before dispatch, across starts in this host session.
    pub missed: u64,
    /// Last v3 failure or grant revocation, cleared after a successful start.
    pub error: Option<String>,
}

pub struct Host {
    apps: BTreeMap<String, App>,
    app_status: BTreeMap<String, AppStatus>,
    apps_changed: bool,
    catalog: watch::Receiver<Vec<Entry>>,
    dropped_chat: AtomicUsize,
    work: Option<SyncSender<Work>>,
    notices: Receiver<String>,
    startup_error: Option<String>,
    active: Arc<AtomicBool>,
    dropped_notices: Arc<AtomicUsize>,
}

impl Host {
    pub fn new() -> Self {
        let (work, jobs) = mpsc::sync_channel(QUEUE_SIZE);
        let (output, notices) = mpsc::sync_channel(QUEUE_SIZE);
        let (updates, catalog) = watch::channel(Vec::new());
        let active = Arc::new(AtomicBool::new(false));
        let dropped_notices = Arc::new(AtomicUsize::new(0));
        let worker_active = Arc::clone(&active);
        let dropped = Arc::clone(&dropped_notices);
        let worker = thread::Builder::new()
            .name("iarsee-plugins".into())
            .spawn(move || run_worker(jobs, output, worker_active, dropped, updates));
        let startup_error = worker.err().map(|error| {
            format!(
                "Could not start plugin worker: {}",
                plain_notice(&error.to_string())
            )
        });
        Self {
            apps: BTreeMap::new(),
            app_status: BTreeMap::new(),
            apps_changed: false,
            work: startup_error.is_none().then_some(work),
            catalog,
            dropped_chat: AtomicUsize::new(0),
            notices,
            startup_error,
            active,
            dropped_notices,
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let mut entries = self.catalog.borrow().clone();
        for entry in &mut entries {
            if let Some(app) = self.apps.get(&entry.id) {
                app.render(entry);
            } else if let Some(status) = self.app_status.get(&entry.id) {
                status.render(entry);
            }
        }
        entries
    }

    pub fn changed(&mut self) -> bool {
        let mut dirty = std::mem::take(&mut self.apps_changed);
        if self.catalog.has_changed().unwrap_or(false) {
            self.catalog.borrow_and_update();
            dirty = true;
        }
        for app in self.apps.values_mut() {
            dirty |= app.changed();
        }
        dirty
    }

    pub fn invoke(&self, id: &str, input: &str) -> Result<(), String> {
        if input.len() > MAX_TEXT_BYTES || input.chars().any(char::is_control) {
            return Err("Use a single line of at most 2048 bytes.".into());
        }
        if let Some(app) = self.apps.get(id) {
            return app.invoke(input);
        }
        if !self
            .catalog
            .borrow()
            .iter()
            .any(|entry| entry.id == id && entry.command && entry.enabled)
        {
            return Err("Enable this local app in /plugin first.".into());
        }
        self.work
            .as_ref()
            .ok_or("Plugin worker unavailable")?
            .try_send(Work::Invoke(id.into(), input.into()))
            .map_err(|_| "Plugin queue unavailable. Try again.".into())
    }

    /// Accepts either the full `/plugin …` command or its argument string.
    pub fn command(&mut self, input: &str) -> String {
        if matches!(input.trim(), "reload" | "/plugin reload") {
            *self = Self::new();
            return "Rescanning packages. All previous grants have expired.".into();
        }
        if matches!(input.trim(), "list" | "/plugin list") {
            return self
                .entries()
                .into_iter()
                .map(|e| format!("{}: {}", e.id, if e.enabled { "on" } else { "off" }))
                .collect::<Vec<_>>()
                .join(" · ");
        }
        self.queue(input)
            .err()
            .unwrap_or("Plugin request queued.")
            .into()
    }

    pub fn queue(&mut self, input: &str) -> Result<(), &'static str> {
        let mut words = input.split_whitespace().peekable();
        if words.peek() == Some(&"/plugin") {
            words.next();
        }
        let work = match (words.next(), words.next(), words.next()) {
            (None | Some("help"), None, None) => return Err(plugin_help()),
            (Some("disable"), Some(id), None) if self.stop_app(id, None) => return Ok(()),
            (Some("enable"), Some(id), None)
                if self
                    .catalog
                    .borrow()
                    .iter()
                    .any(|e| e.id == id && e.app.is_some()) =>
            {
                return Err("Review channel access and enable this app in /plugin.");
            }
            (Some("enable"), Some(id), None) if valid_id(id) => Work::Enable(id.into()),
            (Some("disable"), Some(id), None) if valid_id(id) => Work::Disable(id.into()),
            _ => return Err(plugin_help()),
        };
        let Some(sender) = &self.work else {
            return Err("Plugin worker is unavailable.");
        };
        match sender.try_send(work) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("Plugin worker is busy; try the command again."),
            Err(TrySendError::Disconnected(_)) => Err("Plugin worker is unavailable."),
        }
    }

    /// The caller must use `iarsee Lab` only for the built-in offline workspace.
    /// Feed this from new demo chat dispatch, never from history rendering.
    pub fn message(&self, network: &str, channel: &str, line: &Line) {
        if !self.active.load(Ordering::Relaxed) || !demo_channel_chat(network, channel, line) {
            return;
        }
        let mut end = line.text.len().min(MAX_TEXT_BYTES);
        while !line.text.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(sender) = &self.work
            && sender
                .try_send(Work::Chat {
                    channel: channel.into(),
                    nick: line.nick.clone(),
                    text: line.text[..end].into(),
                    highlight: line.highlight,
                })
                .is_err()
        {
            self.dropped_chat.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn drain(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        self.drain_app_failures(&mut notices);
        notices.extend(self.startup_error.take());
        notices.extend(self.notices.try_iter().take(QUEUE_SIZE));
        let missed = self.dropped_chat.swap(0, Ordering::Relaxed);
        if missed > 0 {
            notices.push(format!("Plugin worker missed {missed} demo messages."));
        }
        let dropped = self.dropped_notices.swap(0, Ordering::Relaxed);
        if dropped != 0 {
            notices.push(format!(
                "Plugin notice queue was full; dropped {dropped} notices."
            ));
        }
        notices
    }
}

fn plugin_help() -> &'static str {
    "Usage: /plugin list | enable <id> | disable <id> | reload | help. Reload revokes all grants. Open an enabled app with /app <id>."
}

fn demo_channel_chat(network: &str, channel: &str, line: &Line) -> bool {
    network == DEMO_NETWORK
        && line.kind == Kind::Chat
        && (2..=128).contains(&channel.len())
        && channel.starts_with('#')
        && !channel
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, ',' | ':'))
        && (1..=128).contains(&line.nick.len())
}

enum Work {
    Invoke(String, String),
    Enable(String),
    Disable(String),
    Chat {
        channel: String,
        nick: String,
        text: String,
        highlight: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    id: String,
    component: String,
    permissions: Vec<Permission>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    actions: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
enum Permission {
    #[serde(rename = "demo.channel-chat")]
    DemoChannelChat,
    #[serde(rename = "channel.read")]
    Read,
    #[serde(rename = "channel.activity")]
    Activity,
    #[serde(rename = "channel.commands")]
    Commands,
    #[serde(rename = "channel.draft")]
    Draft,
    #[serde(rename = "channel.reply")]
    Reply,
    #[serde(rename = "app.storage")]
    Storage,
}

impl Manifest {
    fn parse(text: &str, directory_name: &str) -> Result<Self, String> {
        let manifest: Self =
            toml::from_str(text).map_err(|_| "invalid manifest syntax or fields")?;
        let label = |s: &str, max: usize| {
            !s.is_empty()
                && s.trim() == s
                && s.len() <= max
                && s.is_ascii()
                && !s.chars().any(char::is_control)
        };
        let app = label(&manifest.title, 40)
            && manifest.actions.len() <= if manifest.version == 3 { 5 } else { 4 }
            && manifest
                .actions
                .iter()
                .enumerate()
                .all(|(i, a)| label(a, 12) && !manifest.actions[..i].contains(a));
        let permissions = &manifest.permissions;
        let valid = match manifest.version {
            1 => {
                permissions == &[Permission::DemoChannelChat]
                    && manifest.title.is_empty()
                    && manifest.actions.is_empty()
            }
            2 => app && permissions.is_empty(),
            3 => {
                app && !(permissions.contains(&Permission::Read)
                    && permissions.contains(&Permission::Commands))
                    && (!permissions.contains(&Permission::Reply)
                        || permissions.contains(&Permission::Commands))
                    && permissions.iter().enumerate().all(|(i, p)| {
                        *p != Permission::DemoChannelChat && !permissions[..i].contains(p)
                    })
            }
            _ => false,
        };
        if !valid {
            return Err("Invalid plugin version, permissions, title or action labels".into());
        }
        if !valid_id(&manifest.id) || manifest.id != directory_name {
            return Err("id must match the package directory and use lowercase ASCII letters, digits, '-' or '_'".into());
        }
        let stem = manifest
            .component
            .strip_suffix(".wasm")
            .or_else(|| manifest.component.strip_suffix(".wat"))
            .or_else(|| {
                let path = Path::new(&manifest.component);
                (manifest.version == 3 && native_component(path)).then(|| {
                    manifest
                        .component
                        .strip_suffix(".exe")
                        .unwrap_or(&manifest.component)
                })
            });
        if !stem.is_some_and(valid_id) {
            return Err("Expected a local .wasm, .wat or v3 native executable filename".into());
        }
        Ok(manifest)
    }
}

// Unix packaging can use extensionless executables. A native component must
// still pass the manifest stem, explicit approval and fingerprint checks.
fn native_component(path: &Path) -> bool {
    match path.extension() {
        Some(ext) => ext == "exe",
        None => cfg!(unix),
    }
}

fn valid_id(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

struct Package {
    component: PathBuf,
    digest: Option<String>,
    permission: Option<Permission>,
    entry: Entry,
}

fn discover(root: &Path, packages: &mut BTreeMap<String, Package>, notify: &impl Fn(String)) {
    if fs::symlink_metadata(root).is_ok_and(|metadata| is_link(&metadata)) {
        notify("Ignored linked plugin directory.".into());
        return;
    }
    let listed = fs::read_dir(root);
    let entries = match listed {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            notify(format!("Cannot list local plugins: {error}"));
            return;
        }
    };
    for (index, entry) in entries.enumerate() {
        if index == MAX_DIRECTORY_ENTRIES {
            notify(format!(
                "Stopped scanning plugins after {MAX_DIRECTORY_ENTRIES} directory entries."
            ));
            break;
        }
        let result = entry.and_then(|entry| {
            let metadata = entry.metadata()?;
            Ok((entry, metadata))
        });
        let (entry, metadata) = match result {
            Ok(result) => result,
            Err(error) => {
                notify(format!("Cannot read plugin directory entry: {error}"));
                continue;
            }
        };
        if !metadata.is_dir() || is_link(&metadata) {
            continue;
        }
        let name = entry.file_name();
        if name == packages::STATE_DIR {
            continue;
        }
        let Some(name) = name.to_str().filter(|name| valid_id(name)) else {
            notify("Ignored plugin directory with an invalid name.".into());
            continue;
        };
        if packages.contains_key(name) {
            continue;
        }
        if packages.len() == MAX_PACKAGES {
            notify(format!(
                "Stopped loading manifests after {MAX_PACKAGES} packages."
            ));
            break;
        }
        let manifest = packages::inspect(&entry.path()).and_then(|verified| {
            if let Some(v) = verified {
                Ok((v.manifest, Some(v.publisher), Some(v.component_sha256)))
            } else {
                let bytes = read_bounded(&entry.path().join("plugin.toml"), MAX_MANIFEST_BYTES)?;
                let text = std::str::from_utf8(&bytes).map_err(|_| "manifest is not UTF-8")?;
                Ok((Manifest::parse(text, name)?, None, None))
            }
        });
        match manifest {
            Ok((manifest, publisher, digest)) => {
                let component = entry.path().join(&manifest.component);
                let mut app =
                    (manifest.version == 3).then(|| Spec::new(&component, &manifest.permissions));
                if let Some(spec) = &mut app {
                    spec.digest.clone_from(&digest);
                    if !spec.native && spec.digest.is_none() {
                        use sha2::{Digest, Sha256};
                        match read_bounded(&component, 4 * 1024 * 1024) {
                            Ok(bytes) => {
                                spec.digest = Some(format!("{:x}", Sha256::digest(&bytes)))
                            }
                            Err(_) => {
                                notify(format!("Cannot inspect plugin {name}."));
                                continue;
                            }
                        }
                    }
                    if spec.native && digest.is_some() && spec.fingerprint != digest {
                        spec.approved = false;
                        spec.fingerprint = None;
                    }
                }
                let permission = manifest.permissions.first().copied();
                let entry = Entry {
                    id: manifest.id.clone(),
                    publisher,
                    title: if manifest.version == 1 {
                        manifest.id.clone()
                    } else {
                        manifest.title
                    },
                    actions: manifest.actions,
                    command: manifest.version >= 2,
                    app,
                    ..Entry::default()
                };
                packages.insert(
                    manifest.id,
                    Package {
                        component,
                        digest,
                        permission,
                        entry,
                    },
                );
            }
            Err(error) => notify(format!("Plugin {name}: {error}")),
        }
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || is_link(&metadata) || metadata.len() > max as u64 {
        return Err(format!("expected a regular file of at most {max} bytes"));
    }
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > max {
        return Err(format!("file exceeds {max} bytes"));
    }
    Ok(bytes)
}

fn engine() -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    config.consume_fuel(true);
    config.max_wasm_stack(256 * 1024);
    config.wasm_component_model(true);
    #[cfg(unix)]
    wasm_worker::configure_engine(&mut config);
    Engine::new(&config)
}

struct Plugin {
    store: Store<StoreLimits>,
    handler: Handler,
    panel: Vec<String>,
}
enum Handler {
    Chat(TypedFunc<(String, String, String, bool), (Option<String>,)>),
    Command(TypedFunc<(String,), (String,)>),
}

impl Plugin {
    fn load(
        engine: &Engine,
        bytes: &[u8],
        permission: Option<Permission>,
    ) -> wasmtime::Result<Self> {
        let (mut store, instance) = Self::instantiate(engine, bytes, 2 * 1024 * 1024, FUEL)?;
        let handler = match permission {
            Some(Permission::DemoChannelChat) => {
                Handler::Chat(instance.get_typed_func(&mut store, "on-message")?)
            }
            None => Handler::Command(instance.get_typed_func(&mut store, "on-command")?),
            _ => {
                return Err(wasmtime::Error::msg(
                    "Channel apps require explicit activation",
                ));
            }
        };
        Ok(Self {
            store,
            handler,
            panel: vec![],
        })
    }

    fn instantiate(
        engine: &Engine,
        bytes: &[u8],
        memory: usize,
        fuel: u64,
    ) -> wasmtime::Result<(Store<StoreLimits>, wasmtime::component::Instance)> {
        let component = Component::new(engine, bytes)?;
        let limits = StoreLimitsBuilder::new()
            .memory_size(memory)
            .table_elements(1024)
            .instances(8)
            // Wasmtime's byte limit applies to each linear memory individually.
            .memories(1)
            .tables(2)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(fuel)?;
        let linker = Linker::new(engine);
        let instance = linker.instantiate(&mut store, &component)?;
        Ok((store, instance))
    }

    fn invoke(&mut self, input: String) -> wasmtime::Result<()> {
        let Handler::Command(handler) = &self.handler else {
            return Ok(());
        };
        self.store.set_fuel(FUEL)?;
        let (result,) = handler.call(&mut self.store, (input,))?;
        self.panel = result.lines().take(6).map(plain_notice).collect();
        Ok(())
    }

    fn message(
        &mut self,
        channel: &str,
        nick: &str,
        text: &str,
        highlight: bool,
    ) -> wasmtime::Result<Option<String>> {
        let Handler::Chat(on_message) = &self.handler else {
            return Ok(None);
        };
        self.store.set_fuel(FUEL)?;
        let (notice,) = on_message.call(
            &mut self.store,
            (channel.into(), nick.into(), text.into(), highlight),
        )?;
        Ok(notice)
    }
}

fn run_worker(
    jobs: Receiver<Work>,
    output: SyncSender<String>,
    active: Arc<AtomicBool>,
    dropped: Arc<AtomicUsize>,
    updates: watch::Sender<Vec<Entry>>,
) {
    let notify = |message: String| {
        if let Err(TrySendError::Full(_)) = output.try_send(plain_notice(&message)) {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        notify("Cannot start plugin supervisor".into());
        return;
    };
    let mut packages = BTreeMap::new();
    for root in crate::platform::plugin_dirs() {
        discover(&root, &mut packages, &notify);
    }
    let mut enabled = BTreeMap::<String, wasm_worker::Worker>::new();
    let publish = |enabled: &BTreeMap<String, wasm_worker::Worker>| {
        let entries = packages
            .iter()
            .map(|(id, p)| {
                let mut entry = p.entry.clone();
                if let Some(plugin) = enabled.get(id) {
                    entry.enabled = true;
                    entry.panel = plugin.panel.clone();
                }
                entry
            })
            .collect::<Vec<_>>();
        updates.send_if_modified(|old| {
            if *old == entries {
                false
            } else {
                *old = entries;
                true
            }
        });
    };
    publish(&enabled);
    while let Ok(work) = jobs.recv() {
        if updates.is_closed() {
            break;
        }
        let changed = !matches!(work, Work::Chat { .. });
        let previous = enabled.len();
        match work {
            Work::Invoke(id, input) => {
                if let Some(plugin) = enabled.get_mut(&id) {
                    if runtime.block_on(plugin.invoke(input)).is_err() {
                        enabled.remove(&id);
                        notify(format!("Plugin {id} stopped after a failed command."));
                    }
                } else {
                    notify(format!("Plugin {id} is disabled."));
                }
            }
            Work::Enable(id) if enabled.contains_key(&id) => {
                notify(format!("Plugin {id} is already enabled."));
            }
            Work::Enable(id) => {
                let Some(package) = packages.get(&id) else {
                    notify(format!("Unknown local plugin: {id}"));
                    continue;
                };
                if package.entry.app.is_some() {
                    notify("Enable channel apps through /plugin.".into());
                    continue;
                }
                let result = packages::read_component(
                    &package.component,
                    MAX_COMPONENT_BYTES,
                    package.digest.as_deref(),
                )
                .and_then(|bytes| {
                    runtime.block_on(wasm_worker::Worker::start(
                        &bytes,
                        if package.permission.is_some() { 1 } else { 2 },
                    ))
                });
                match result {
                    Ok(plugin) => {
                        enabled.insert(id.clone(), plugin);
                        let scope = if package.entry.command {
                            "local commands only"
                        } else {
                            "demo channel chat"
                        };
                        notify(format!("Plugin {id} enabled for {scope}."));
                    }
                    Err(error) => notify(format!("Cannot enable plugin {id}: {error}")),
                }
            }
            Work::Disable(id) => {
                if enabled.remove(&id).is_some() {
                    notify(format!("Plugin {id} disabled."));
                } else if packages.contains_key(&id) {
                    notify(format!("Plugin {id} is already disabled."));
                } else {
                    notify(format!("Unknown local plugin: {id}"));
                }
            }
            Work::Chat {
                channel,
                nick,
                text,
                highlight,
            } => enabled.retain(|id, plugin| {
                match runtime.block_on(plugin.message(&channel, &nick, &text, highlight)) {
                    Ok(notice) => {
                        if let Some(notice) = notice {
                            let notice = plain_notice(&notice);
                            if !notice.is_empty() {
                                notify(format!("Plugin {id}: {notice}"));
                            }
                        }
                        true
                    }
                    Err(_) => {
                        notify(format!("Plugin {id} stopped after a failed chat event."));
                        false
                    }
                }
            }),
        }
        if changed || previous != enabled.len() {
            active.store(enabled.values().any(|p| p.version == 1), Ordering::Relaxed);
            publish(&enabled);
        }
    }
}

fn plain_notice(text: &str) -> String {
    text.chars()
        .map(|ch| if unsafe_display_char(ch) { ' ' } else { ch })
        .take(MAX_NOTICE_CHARS)
        .collect::<String>()
        .trim()
        .into()
}

pub(crate) fn unsafe_display_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MANIFEST: &str = include_str!("../plugins/message-counter/plugin.toml");
    const SAMPLE_COMPONENT: &[u8] = include_bytes!("../plugins/message-counter/counter.wat");

    #[test]
    fn empty_linker_memory_and_execution_limits_are_enforced() {
        let engine = engine().unwrap();
        let instantiate = |wat: &str| Plugin::instantiate(&engine, wat.as_bytes(), 65536, FUEL);
        let empty = "(component (core module $m (memory 1)) (core instance (instantiate $m)))";
        assert!(instantiate(empty).is_ok());
        for denied in [
            r#"(component (import "host-access" (func)))"#,
            "(component (core module $m (memory 2)) (core instance (instantiate $m)))",
            "(component (core module $m (memory 1)) (core instance (instantiate $m)) (core instance (instantiate $m)))",
            "(component (core module $m (func $start (loop br 0)) (start $start)) (core instance (instantiate $m)))",
        ] {
            Component::new(&engine, denied).expect("fixture must be a valid component");
            assert!(instantiate(denied).is_err());
        }
    }

    #[test]
    fn local_app_keeps_state_and_cannot_subscribe_to_chat() {
        let manifest = include_str!("../plugins/tally/plugin.toml");
        let spec = Manifest::parse(manifest, "tally").unwrap();
        assert_eq!(spec.actions, ["A", "B", "Reset"]);
        for bad in [
            manifest.replace("[]", "[\"demo.channel-chat\"]"),
            manifest.replace("\"B\"", "\"A\""),
        ] {
            assert!(Manifest::parse(&bad, "tally").is_err());
        }
        let mut plugin = Plugin::load(
            &engine().unwrap(),
            include_bytes!("../plugins/tally/tally.wat"),
            None,
        )
        .unwrap();
        assert_eq!(plugin.message("#demo", "Ada", "A", false).unwrap(), None);
        for (arg, expected) in [
            ("", "A: 0   B: 0"),
            ("B", "A: 0   B: 1"),
            ("A", "A: 1   B: 1"),
            ("Reset", "A: 0   B: 0"),
        ] {
            plugin.invoke(arg.into()).unwrap();
            assert_eq!(plugin.panel[1], expected);
        }
        assert!(Plugin::load(&engine().unwrap(), SAMPLE_COMPONENT, None).is_err());
    }

    #[test]
    fn sample_counts_messages_and_returns_a_notice() {
        let manifest = Manifest::parse(SAMPLE_MANIFEST, "message-counter").unwrap();
        let mut plugin = Plugin::load(
            &engine().unwrap(),
            SAMPLE_COMPONENT,
            Some(manifest.permissions[0]),
        )
        .unwrap();
        for _ in 0..4 {
            assert_eq!(
                plugin.message("#demo", "Ada", "hello!", false).unwrap(),
                None
            );
        }
        assert_eq!(
            plugin
                .message("#demo", "Ada", "hello again!", true)
                .unwrap()
                .as_deref(),
            Some("Counted five demo channel messages.")
        );
        assert_eq!(
            plugin.message("#demo", "Ada", "hello!", false).unwrap(),
            None
        );
    }

    #[test]
    fn manifest_rejects_extra_permissions_and_external_paths() {
        for candidate in [
            SAMPLE_MANIFEST.replace("demo.channel-chat", "private-messages"),
            SAMPLE_MANIFEST.replace(
                "\"demo.channel-chat\"",
                "\"demo.channel-chat\", \"demo.channel-chat\"",
            ),
            SAMPLE_MANIFEST.replace("counter.wat", "../counter.wat"),
            SAMPLE_MANIFEST.replace("version = 1", "version = 2"),
        ] {
            assert!(Manifest::parse(&candidate, "message-counter").is_err());
        }
    }

    #[test]
    fn only_offline_channel_chat_is_eligible() {
        let mut line = Line {
            nick: "Ada".into(),
            ..Line::default()
        };
        assert!(demo_channel_chat(DEMO_NETWORK, "#demo", &line));
        assert!(!demo_channel_chat("Live IRC", "#demo", &line));
        for name in ["Status", "Ada", "&local", "#", "#one,#two"] {
            assert!(!demo_channel_chat(DEMO_NETWORK, name, &line));
        }
        line.kind = Kind::Notice;
        assert!(!demo_channel_chat(DEMO_NETWORK, "#demo", &line));
    }
}
