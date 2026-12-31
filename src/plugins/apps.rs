//! v3: a private event queue and runtime per app. Grants and output handles
//! belong to one instance; disabling it drops both immediately.
use super::*;
use iarsee_sdk::{Event, View};
#[cfg(test)]
use std::process::Stdio;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc as mailbox, oneshot};
#[cfg(test)]
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

const FRAME: usize = 16 * 1024;
const APP_FUEL: u64 = 2_000_000;
const ACTION_SLOTS: usize = 4;
const NATIVE_DEADLINE: Duration = Duration::from_secs(3);
const CLEANUP_DEADLINE: Duration = Duration::from_secs(1);
type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub key: (usize, usize),
    pub network: String,
    pub channel: String,
}

impl Scope {
    pub fn label(&self) -> String {
        format!("{} on {}", self.channel, self.network)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    path: PathBuf,
    pub native: bool,
    pub approved: bool,
    pub fingerprint: Option<String>,
    pub(super) digest: Option<String>,
    pub isolated: bool,
    pub storage: bool,
    pub reply: bool,
    pub read: bool,
    pub commands: bool,
    pub activity: bool,
    pub draft: bool,
}

impl Spec {
    pub(super) fn new(path: &Path, permissions: &[Permission]) -> Self {
        let native = !path
            .extension()
            .is_some_and(|ext| ext == "wasm" || ext == "wat");
        let authorized = native.then(|| native_path(path).ok()).flatten();
        let fingerprint = authorized.as_deref().and_then(native::fingerprint);
        let isolated = authorized.as_ref().is_some_and(|exe| {
            std::env::args_os()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|pair| pair[0] == "--isolated-app" && Path::new(&pair[1]) == exe)
        });
        let approved = !native || fingerprint.is_some();
        Self {
            path: authorized.unwrap_or_else(|| path.into()),
            native,
            approved,
            fingerprint,
            digest: None,
            isolated,
            storage: permissions.contains(&Permission::Storage),
            reply: permissions.contains(&Permission::Reply),
            read: permissions.contains(&Permission::Read),
            commands: permissions.contains(&Permission::Commands),
            activity: permissions.contains(&Permission::Activity),
            draft: permissions.contains(&Permission::Draft),
        }
    }

    pub fn scoped(&self) -> bool {
        self.read || self.draft || self.commands || self.activity
    }

    pub fn file_label(&self) -> String {
        self.path.display().to_string()
    }
}

// Never infer native authorization from a manifest, a chat message or a stored preference.
fn native_path(path: &Path) -> Result<PathBuf> {
    let denied = crate::platform::native_denied_message();
    let absolute = std::path::absolute(path).map_err(|_| denied)?;
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if !args.windows(2).any(|pair| {
        (pair[0] == "--native-app" || pair[0] == "--isolated-app")
            && Path::new(&pair[1]) == absolute
    }) {
        return Err(denied.into());
    }
    for dir in absolute.ancestors().take(3) {
        if is_link(&fs::symlink_metadata(dir).map_err(|_| denied)?) {
            return Err(denied.into());
        }
    }
    if !crate::platform::is_executable_file(&absolute)
        || absolute
            .to_str()
            .is_none_or(|s| s.chars().any(unsafe_display_char))
    {
        return Err(denied.into());
    }
    Ok(absolute)
}

impl Host {
    pub fn take_replies(&self) -> Vec<(Scope, String)> {
        self.apps
            .values()
            .filter_map(|app| {
                let mut state = app.state.lock().unwrap();
                if state.stopped || app.worker.is_finished() {
                    return None;
                }
                Some((app.scope.clone()?, state.reply.take()?))
            })
            .collect()
    }

    pub fn start_app(&mut self, id: &str, scope: Option<Scope>) -> Result<()> {
        let spec = self
            .catalog
            .borrow()
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.app.clone())
            .ok_or("App not found")?;
        if self.apps.get(id).is_some_and(|app| !app.failed()) {
            return Err("Disable this app before changing its grant.".into());
        }
        if !spec.approved {
            return Err("Native app locked. See sdk/README.md.".into());
        }
        if spec.scoped() != scope.is_some() {
            return Err("Select an active channel first.".into());
        }
        self.stop_app(id, None);
        if self.apps.len() >= MAX_RUNNING_APPS {
            return Err("Disable an app before running more than eight v3 apps.".into());
        }
        let previous = self.app_status.get(id).cloned().unwrap_or_default();
        match App::start(spec, scope, previous) {
            Ok(app) => {
                self.apps.insert(id.into(), app);
            }
            Err(error) => {
                self.app_status.entry(id.into()).or_default().error = Some(error.clone());
                self.apps_changed = true;
                return Err(error);
            }
        }
        self.apps_changed = true;
        Ok(())
    }

    pub fn action(&self, id: &str, label: &str) -> Result<()> {
        if !self
            .catalog
            .borrow()
            .iter()
            .any(|e| e.id == id && e.actions.iter().any(|s| s == label))
        {
            return Err("Unknown app action".into());
        }
        if let Some(app) = self.apps.get(id) {
            return app.send(Event::Action {
                label: label.into(),
            });
        }
        self.invoke(id, label)
    }

    pub fn revoke(&mut self, network: usize, buffer: Option<usize>) {
        self.revoke_matching(|scope| {
            scope.key.0 == network && buffer.is_none_or(|b| scope.key.1 == b)
        });
    }

    pub fn revoke_all_channels(&mut self) {
        self.revoke_matching(|_| true);
    }

    fn revoke_matching(&mut self, matches: impl Fn(&Scope) -> bool) {
        let revoked: Vec<_> = self
            .apps
            .iter()
            .filter(|(_, app)| app.scope.as_ref().is_some_and(&matches))
            .map(|(id, _)| id.clone())
            .collect();
        for id in revoked {
            self.stop_app(&id, Some("Channel access revoked"));
        }
    }

    pub(super) fn stop_app(&mut self, id: &str, reason: Option<&str>) -> bool {
        let Some(app) = self.apps.remove(id) else {
            return false;
        };
        let mut state = app.state.lock().unwrap();
        let reason = reason.or_else(|| app.worker.is_finished().then_some("App worker exited"));
        state.stop(reason);
        self.app_status.insert(id.into(), state.status.clone());
        self.apps_changed = true;
        true
    }

    pub(super) fn drain_app_failures(&mut self, notices: &mut Vec<String>) {
        let failed: Vec<_> = self
            .apps
            .iter()
            .filter(|(_, app)| app.failed())
            .map(|(id, _)| id.clone())
            .collect();
        for id in failed {
            self.stop_app(&id, Some("App worker exited"));
            if let Some(error) = &self.app_status[&id].error {
                notices.push(format!("App {id} stopped: {error}"));
            }
        }
    }

    pub fn channel_activity(
        &mut self,
        key: (usize, usize),
        network: &str,
        channel: &str,
        kind: &'static str,
    ) {
        for app in self.apps.values_mut() {
            if app.activity && app.matches(key, network, channel) {
                app.observe(Event::Activity { kind: kind.into() });
            }
        }
    }

    pub fn channel_chat(&mut self, key: (usize, usize), network: &str, channel: &str, line: &Line) {
        if !matches!(line.kind, Kind::Chat | Kind::Action)
            || line.nick.is_empty()
            || line.nick.len() > 128
            || line
                .nick
                .chars()
                .any(|c| unsafe_display_char(c) || c.is_whitespace())
            || line.text.contains('\x01')
        {
            return;
        }
        if line.kind == Kind::Action {
            self.channel_activity(key, network, channel, "action");
            return;
        }
        self.channel_activity(key, network, channel, "message");
        for (id, app) in &mut self.apps {
            if !app.matches(key, network, channel) {
                continue;
            }
            if app.read {
                app.chat(line);
            } else if app.commands
                && let Some(input) = request_for(id, &line.text)
            {
                app.observe(Event::Request {
                    nick: line.nick.clone(),
                    input: input.into(),
                });
            }
        }
    }

    pub fn check_draft(&self, id: &str, expected: &str, active: &Scope) -> Result<()> {
        let app = self.apps.get(id).ok_or("App disabled")?;
        let state = app.state.lock().unwrap();
        if app.scope.as_ref() != Some(active)
            || app.worker.is_finished()
            || state.view.as_ref().and_then(|view| view.draft.as_deref()) != Some(expected)
        {
            return Err("Draft changed or channel is no longer selected.".into());
        }
        Ok(())
    }
}

/// Only an explicit command at the start of an ordinary message is addressed
/// to an app. Never truncate into a different command or forward raw IRC codes.
fn request_for<'a>(id: &str, text: &'a str) -> Option<&'a str> {
    let request = text.strip_prefix('!')?;
    let (target, args) = request.split_once(' ').unwrap_or((request, ""));
    (target == id && args.len() <= MAX_TEXT_BYTES && !args.chars().any(unsafe_display_char))
        .then_some(args.trim_start_matches(' '))
}

fn is_observation(event: &Event) -> bool {
    matches!(
        event,
        Event::Chat { .. } | Event::Request { .. } | Event::Activity { .. }
    )
}

#[derive(Default, Clone)]
pub(super) struct AppStatus {
    missed: u64,
    error: Option<String>,
}

impl AppStatus {
    pub(super) fn render(&self, entry: &mut Entry) {
        entry.missed = self.missed;
        entry.error = self.error.clone();
    }
}

// Serialize admission, dispatch and revocation. Never hold this lock during guest I/O or WASM.
#[derive(Default)]
struct AppState {
    storage: Option<snapshot::Slot>,
    can_reply: bool,
    reply: Option<String>,
    last_reply: Option<Instant>,
    status: AppStatus,
    view: Option<View>,
    pending_gap: u64,
    queued_chat: u64,
    stopped: bool,
    dirty: bool,
}

impl AppState {
    fn stop(&mut self, reason: Option<&str>) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.dirty = true;
        self.view = None;
        self.reply = None;
        self.status.missed = self.status.missed.saturating_add(self.queued_chat);
        self.queued_chat = 0;
        if let Some(reason) = reason {
            self.status.error = Some(reason.into());
        }
    }

    fn dispatch(&mut self, event: &Event) -> bool {
        if self.stopped {
            return false;
        }
        if is_observation(event) {
            self.queued_chat -= 1;
        }
        true
    }

    fn publish(&mut self, event: &Event, mut view: View) {
        if self.stopped {
            return;
        }
        if is_observation(event) || matches!(event, Event::Gap { .. }) {
            view.draft = self
                .view
                .as_mut()
                .and_then(|previous| previous.draft.take());
        }
        self.status.error = None;
        self.view = Some(view);
        self.dirty = true;
    }

    fn flush_gap(&mut self, tx: &mailbox::Sender<QueuedEvent>) {
        if !self.stopped
            && self.pending_gap > 0
            && tx.capacity() > ACTION_SLOTS
            && tx
                .try_send(
                    Event::Gap {
                        missed: self.pending_gap,
                    }
                    .into(),
                )
                .is_ok()
        {
            self.pending_gap = 0;
        }
    }
}

struct QueuedEvent {
    event: Event,
    gap_before: u64,
}

impl From<Event> for QueuedEvent {
    fn from(event: Event) -> Self {
        Self {
            event,
            gap_before: 0,
        }
    }
}

pub(super) struct App {
    tx: mailbox::Sender<QueuedEvent>,
    state: Arc<Mutex<AppState>>,
    scope: Option<Scope>,
    read: bool,
    commands: bool,
    activity: bool,
    _cancel: oneshot::Sender<()>,
    worker: thread::JoinHandle<()>,
}

impl App {
    fn start(spec: Spec, scope: Option<Scope>, status: AppStatus) -> Result<Self> {
        let (tx, rx) = mailbox::channel(QUEUE_SIZE);
        let (cancel, cancelled) = oneshot::channel();
        let state = Arc::new(Mutex::new(AppState {
            storage: if spec.storage {
                Some(snapshot::Slot::new(
                    &spec.path,
                    scope.as_ref(),
                    spec.fingerprint
                        .as_deref()
                        .or(spec.digest.as_deref())
                        .ok_or("Missing app identity")?,
                )?)
            } else {
                None
            },
            can_reply: spec.reply,
            status,
            ..AppState::default()
        }));
        let worker_state = Arc::clone(&state);
        let read = spec.read;
        let commands = spec.commands;
        let activity = spec.activity;
        let worker = thread::Builder::new()
            .name("iarsee-app".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => {
                        runtime.block_on(run(spec, rx, &worker_state, cancelled));
                        // Windows pipe I/O may have a blocking operation outstanding.
                        runtime.shutdown_timeout(CLEANUP_DEADLINE);
                    }
                    Err(_) => worker_state
                        .lock()
                        .unwrap()
                        .stop(Some("Could not initialize app worker")),
                }
            })
            .map_err(|_| "Could not start app worker")?;
        Ok(Self {
            tx,
            state,
            scope,
            read,
            commands,
            activity,
            _cancel: cancel,
            worker,
        })
    }

    pub(super) fn render(&self, entry: &mut Entry) {
        let state = self.state.lock().unwrap();
        state.status.render(entry);
        if state.stopped {
            return;
        }
        if self.worker.is_finished() {
            entry.error = Some("App worker exited".into());
            return;
        }
        entry.enabled = true;
        entry.scope = self.scope.clone();
        if let Some(view) = &state.view {
            entry.panel.clone_from(&view.lines);
            entry.draft.clone_from(&view.draft);
        } else {
            entry.panel.push("Starting app…".into());
        }
    }

    pub(super) fn changed(&mut self) -> bool {
        let mut state = self.state.lock().unwrap();
        state.flush_gap(&self.tx);
        std::mem::take(&mut state.dirty)
    }

    fn failed(&self) -> bool {
        self.state.lock().unwrap().stopped || self.worker.is_finished()
    }

    fn matches(&self, key: (usize, usize), network: &str, channel: &str) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|s| s.key == key && s.network == network && s.channel == channel)
    }

    fn chat(&mut self, line: &Line) {
        self.observe(Event::Chat {
            nick: line.nick.clone(),
            text: line.text[..line.text.floor_char_boundary(MAX_TEXT_BYTES)].into(),
            highlight: line.highlight,
        });
    }

    fn observe(&mut self, event: Event) {
        let mut state = self.state.lock().unwrap();
        if state.stopped || self.tx.is_closed() {
            return;
        }
        // Keep four slots available for interactive events during a chat burst.
        if self.tx.capacity() > ACTION_SLOTS
            && self
                .tx
                .try_send(QueuedEvent {
                    gap_before: state.pending_gap,
                    event,
                })
                .is_ok()
        {
            state.pending_gap = 0;
            state.queued_chat += 1;
        } else {
            state.status.missed = state.status.missed.saturating_add(1);
            state.pending_gap = state.pending_gap.saturating_add(1);
            state.dirty = true;
        }
    }
    pub(super) fn invoke(&self, input: &str) -> Result<()> {
        self.send(if input.is_empty() {
            Event::Open
        } else {
            Event::Command {
                input: input.into(),
            }
        })
    }
    fn send(&self, event: Event) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.stopped {
            return Err("App unavailable".into());
        }
        // A result or reveal action must observe earlier losses before it
        // summarizes the round, even while the chat queue is saturated.
        self.tx
            .try_send(QueuedEvent {
                event,
                gap_before: state.pending_gap,
            })
            .map_err(|_| "App unavailable or busy. Try again.")?;
        state.pending_gap = 0;
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.state.lock().unwrap().stop(None);
        // Dropping the cancellation sender wakes the worker even during a pipe operation.
    }
}

fn checked_view(mut view: View, allow_draft: bool) -> Result<View> {
    if view.lines.len() > 8
        || view
            .lines
            .iter()
            .any(|s| s.chars().count() > MAX_NOTICE_CHARS)
    {
        return Err("Panel exceeds eight lines or 256 characters per line".into());
    }
    view.lines = view.lines.iter().map(|s| plain_notice(s)).collect();
    if let Some(text) = &view.draft
        && (!allow_draft
            || text.trim().is_empty()
            || text.len() > 350
            || text.trim_start().starts_with('/')
            || text.chars().any(unsafe_display_char))
    {
        return Err("Invalid or unauthorized draft".into());
    }
    Ok(view)
}

async fn run(
    spec: Spec,
    rx: mailbox::Receiver<QueuedEvent>,
    state: &Mutex<AppState>,
    mut cancelled: oneshot::Receiver<()>,
) {
    if state.lock().unwrap().stopped {
        return;
    }
    let guest = if spec.native {
        start_native(&spec, state).map(Box::new).map(Guest::Process)
    } else {
        tokio::select! {
            biased;
            _ = &mut cancelled => return,
            guest = wasm_guest(&spec) => guest,
        }
    };
    match guest {
        Ok(guest) => supervise(guest, spec.draft, rx, state, cancelled, NATIVE_DEADLINE).await,
        Err(error) => state.lock().unwrap().stop(Some(&error)),
    }
}

async fn supervise(
    mut guest: Guest,
    allow_draft: bool,
    mut rx: mailbox::Receiver<QueuedEvent>,
    state: &Mutex<AppState>,
    cancelled: oneshot::Receiver<()>,
    deadline: Duration,
) {
    let result = tokio::select! {
        biased;
        _ = cancelled => Ok(()),
        result = serve(&mut guest, allow_draft, &mut rx, state, deadline) => result,
    };
    state.lock().unwrap().stop(result.err().as_deref());
    drop(rx);
    #[cfg(test)]
    if let Guest::Native(app) = guest {
        // Cancellation or a broken frame can leave a partial write. Retire the whole process.
        let Native { mut child, .. } = *app;
        let _ = timeout(CLEANUP_DEADLINE, child.kill()).await;
    }
}

async fn serve(
    guest: &mut Guest,
    allow_draft: bool,
    rx: &mut mailbox::Receiver<QueuedEvent>,
    state: &Mutex<AppState>,
    deadline: Duration,
) -> Result<()> {
    let slot = state.lock().unwrap().storage.clone();
    if let Some(slot) = slot
        && let Some(saved) = slot.load()?
    {
        deliver(
            guest,
            &Event::Restore { state: saved },
            false,
            state,
            deadline,
        )
        .await?;
    }
    let mut next = QueuedEvent::from(Event::Open);
    loop {
        if next.gap_before != 0
            && !deliver(
                guest,
                &Event::Gap {
                    missed: next.gap_before,
                },
                allow_draft,
                state,
                deadline,
            )
            .await?
        {
            return Ok(());
        }
        if !deliver(guest, &next.event, allow_draft, state, deadline).await? {
            return Ok(());
        }
        let received = match guest {
            Guest::Process(app) => loop {
                tokio::select! {
                    ev = rx.recv() => break ev,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if app.exited() { return Err("Native app exited".into()); }
                    }
                }
            },
            #[cfg(test)]
            Guest::Native(app) => tokio::select! {
                biased;
                status = app.child.wait() => return Err(if status.is_ok() {
                    "Native app exited"
                } else {
                    "Could not check native app status"
                }.into()),
                ev = rx.recv() => ev,
            },
            _ => rx.recv().await,
        };
        let Some(received) = received else {
            return Ok(());
        };
        next = received;
    }
}

async fn deliver(
    guest: &mut Guest,
    event: &Event,
    allow_draft: bool,
    state: &Mutex<AppState>,
    deadline: Duration,
) -> Result<bool> {
    if !state.lock().unwrap().dispatch(event) {
        return Ok(false);
    }
    let mut view = match guest {
        Guest::Process(app) => tokio::time::timeout(deadline, app.call(event))
            .await
            .map_err(|_| "Native app exceeded its three-second deadline")??,
        #[cfg(test)]
        Guest::Native(app) => native_call(&mut app.input, &mut app.output, event, deadline).await?,
        #[cfg(test)]
        Guest::Wasm(app) => app.call(event)?,
        #[cfg(not(test))]
        Guest::Worker(app) => app.event(event).await?,
    };
    let interactive = matches!(event, Event::Command { .. } | Event::Action { .. });
    let mut save = None;
    let mut reply = None;
    for line in &view.lines {
        if let Some(value) = line.strip_prefix("@save ") {
            if !interactive || save.is_some() || !snapshot::valid(value) {
                return Err("Invalid app snapshot".into());
            }
            save = Some(value.to_owned());
        } else if let Some(text) = line.strip_prefix("@reply ") {
            if !matches!(event, Event::Request { .. }) || reply.is_some() || !valid_reply(text) {
                return Err("Invalid automatic reply".into());
            }
            reply = Some(text.to_owned());
        }
    }
    view.lines
        .retain(|s| !s.starts_with("@save ") && !s.starts_with("@reply "));
    let view = checked_view(view, allow_draft && interactive)?;
    let mut current = state.lock().unwrap();
    if current.stopped {
        return Ok(false);
    }
    if let Some(text) = reply {
        if !current.can_reply {
            return Err("No automatic reply permission".into());
        }
        if current.reply.is_none()
            && current
                .last_reply
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            current.reply = Some(text);
            current.last_reply = Some(Instant::now());
        }
    }
    let slot = current.storage.clone();
    drop(current);
    if let Some(value) = save {
        slot.ok_or("No storage permission")?.save(&value)?;
    }
    state.lock().unwrap().publish(event, view);
    Ok(true)
}

fn valid_reply(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 300
        && text.trim() == text
        && !text.starts_with(['/', '!', '.'])
        && !text.chars().any(unsafe_display_char)
}

enum Guest {
    Process(Box<launcher::Process>),
    #[cfg(test)]
    #[cfg_attr(not(windows), allow(dead_code))]
    Native(Box<Native>),
    #[cfg(test)]
    Wasm(Wasm),
    #[cfg(not(test))]
    Worker(Box<wasm_worker::Worker>),
}
async fn wasm_guest(spec: &Spec) -> Result<Guest> {
    let bytes = packages::read_component(&spec.path, 4 * 1024 * 1024, spec.digest.as_deref())?;
    // The unit test executable has its own main; the portable smoke test
    // exercises the helper. There is no in-process fallback in the client.
    #[cfg(test)]
    {
        Wasm::from_bytes(&bytes).map(Guest::Wasm)
    }
    #[cfg(not(test))]
    {
        wasm_worker::Worker::start(&bytes, 3)
            .await
            .map(Box::new)
            .map(Guest::Worker)
    }
}
type OnEvent = TypedFunc<(String, String, String, bool), ((String, Option<String>),)>;
pub(super) struct Wasm {
    store: Store<StoreLimits>,
    handler: OnEvent,
}

impl Wasm {
    #[cfg(test)]
    fn load(path: &Path) -> Result<Self> {
        let bytes = read_bounded(path, 4 * 1024 * 1024).map_err(
            |_| "Could not read WASM component (expected a regular file of at most 4 MiB)",
        )?;
        Self::from_bytes(&bytes)
    }
    pub(super) fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let engine = engine().map_err(|_| "Could not initialize Wasmtime")?;
        let (mut store, instance) = Plugin::instantiate(
            &engine,
            bytes,
            16 * 1024 * 1024,
            APP_FUEL,
        )
        .map_err(
            |_| "Could not instantiate WASM component (invalid, unsupported or over its limits)",
        )?;
        let handler = instance
            .get_typed_func(&mut store, "on-event")
            .map_err(|_| "Missing or incompatible WASM on-event export")?;
        Ok(Self { store, handler })
    }
    pub(super) fn call(&mut self, event: &Event) -> Result<View> {
        let (kind, value, author, highlight) = match event {
            Event::Open => ("open", String::new(), "", false),
            Event::Restore { state } => ("restore", state.clone(), "", false),
            Event::Command { input } => ("command", input.clone(), "", false),
            Event::Action { label } => ("action", label.clone(), "", false),
            Event::Request { nick, input } => ("request", input.clone(), nick.as_str(), false),
            Event::Activity { kind } => ("activity", kind.clone(), "", false),
            Event::Chat {
                nick,
                text,
                highlight,
            } => ("chat", text.clone(), nick.as_str(), *highlight),
            Event::Gap { missed } => ("gap", missed.to_string(), "", false),
        };
        self.store
            .set_fuel(APP_FUEL)
            .map_err(|_| "Could not set WASM execution budget")?;
        let ((text, draft),) = self
            .handler
            .call(
                &mut self.store,
                (kind.into(), value, author.into(), highlight),
            )
            .map_err(wasm_call_error)?;
        if text.len() + draft.as_ref().map_or(0, String::len) > FRAME {
            return Err("WASM app reply exceeds 16 KiB".into());
        }
        Ok(View {
            lines: text.lines().take(11).map(str::to_owned).collect(),
            draft,
        })
    }
}

fn wasm_call_error(error: wasmtime::Error) -> String {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => "WASM app exceeded its execution budget",
        Some(wasmtime::Trap::StackOverflow) => "WASM app exceeded its stack limit",
        _ => "WASM app trapped or returned an invalid reply",
    }
    .into()
}

#[cfg(test)]
struct Native {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

fn start_native(spec: &Spec, state: &Mutex<AppState>) -> Result<launcher::Process> {
    let exe = native_path(&spec.path)?;
    let _guard = native::verified_file(&exe, spec.fingerprint.as_deref())?;
    if state.lock().unwrap().stopped {
        return Err("App disabled".into());
    }
    launcher::spawn(&exe, spec.isolated)
}

#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
impl Native {
    fn spawn(mut cmd: Command) -> Result<Self> {
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Could not launch native app")?;
        let input = child.stdin.take().ok_or("Missing app input")?;
        let output = BufReader::new(child.stdout.take().ok_or("Missing app output")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }
}

#[cfg(test)]
async fn native_call(
    input: &mut (impl AsyncWrite + Unpin),
    output: &mut (impl AsyncBufRead + Unpin),
    event: &Event,
    deadline: Duration,
) -> Result<View> {
    timeout(deadline, async {
        let mut request = serde_json::to_vec(event).map_err(|_| "Could not encode app event")?;
        if request.len() > FRAME {
            return Err("App event exceeds 16 KiB".into());
        }
        request.push(b'\n');
        input
            .write_all(&request)
            .await
            .map_err(|_| "Could not write app event")?;
        input
            .flush()
            .await
            .map_err(|_| "Could not flush app event")?;
        let mut reply = Vec::new();
        output
            .take((FRAME + 1) as u64)
            .read_until(b'\n', &mut reply)
            .await
            .map_err(|_| "Could not read native app reply")?;
        if reply.pop() != Some(b'\n') {
            return Err("Incomplete or oversized native app reply".into());
        }
        serde_json::from_slice(&reply).map_err(|_| "Invalid native app reply".into())
    })
    .await
    .map_err(|_| "Native app exceeded its three-second deadline")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_app(scope: Scope) -> (App, mailbox::Receiver<QueuedEvent>) {
        let (tx, rx) = mailbox::channel(QUEUE_SIZE);
        let (cancel, cancelled) = oneshot::channel();
        let worker = thread::spawn(move || {
            let _ = cancelled.blocking_recv();
        });
        let app = App {
            tx,
            state: Arc::default(),
            scope: Some(scope),
            read: true,
            commands: false,
            activity: false,
            _cancel: cancel,
            worker,
        };
        (app, rx)
    }

    #[tokio::test]
    async fn faq_grant_only_permits_throttled_plain_replies() {
        let mut guest = Guest::Wasm(Wasm::load(Path::new("plugins/faq/faq.wat")).unwrap());
        let request = Event::Request {
            nick: "Ada".into(),
            input: "join".into(),
        };
        let state = Mutex::new(AppState {
            queued_chat: 4,
            ..Default::default()
        });
        assert!(
            deliver(&mut guest, &request, false, &state, NATIVE_DEADLINE)
                .await
                .is_err()
        );
        state.lock().unwrap().can_reply = true;
        deliver(&mut guest, &request, false, &state, NATIVE_DEADLINE)
            .await
            .unwrap();
        let text = state.lock().unwrap().reply.take().unwrap();
        assert!(text.starts_with("To join a channel"));
        deliver(&mut guest, &request, false, &state, NATIVE_DEADLINE)
            .await
            .unwrap();
        assert!(state.lock().unwrap().reply.is_none());
        state.lock().unwrap().last_reply = None;
        deliver(
            &mut guest,
            &Event::Action {
                label: "Pause".into(),
            },
            false,
            &state,
            NATIVE_DEADLINE,
        )
        .await
        .unwrap();
        deliver(&mut guest, &request, false, &state, NATIVE_DEADLINE)
            .await
            .unwrap();
        assert!(state.lock().unwrap().reply.is_none());
        for invalid in [
            "",
            "!faq",
            " /join",
            "/me",
            ".cmd",
            "abc\r\n",
            "\x01ACTION foo\x01",
        ] {
            assert!(!valid_reply(invalid));
        }
    }

    #[tokio::test]
    async fn studio_requires_storage_and_saves_only_its_two_counters() {
        let mut app = Wasm::load(Path::new("plugins/studio/studio.wat")).unwrap();
        app.call(&Event::Restore { state: "23".into() }).unwrap();
        let panel = app.call(&Event::Open).unwrap();
        assert!(panel.lines.iter().any(|s| s == "Notes captured: 3"));
        let input = Event::Command {
            input: "note private".into(),
        };
        let view = app.call(&input).unwrap();
        assert_eq!(view.lines.last().unwrap(), "@save 24");
        assert!(!view.lines.join("").contains("private"));
        assert!(
            deliver(
                &mut Guest::Wasm(app),
                &input,
                false,
                &Mutex::default(),
                NATIVE_DEADLINE
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn stop_all_channel_apps_leaves_local_tools_running() {
        let mut host = Host::new();
        for (i, id) in ["one", "two", "local"].into_iter().enumerate() {
            let (mut app, _rx) = queued_app(Scope {
                key: (i, 1),
                network: id.into(),
                channel: "#test".into(),
            });
            if id == "local" {
                app.scope = None;
                app.read = false;
            }
            host.apps.insert(id.into(), app);
        }
        host.revoke_all_channels();
        assert_eq!(host.apps.len(), 1);
        assert!(host.apps.contains_key("local"));
        assert_eq!(host.app_status.len(), 2);
    }

    #[test]
    fn overload_recovers_with_one_free_chat_slot_and_keeps_a_cumulative_count() {
        let scope = Scope {
            key: (1, 2),
            network: "Test".into(),
            channel: "#test".into(),
        };
        let (mut app, mut rx) = queued_app(scope.clone());
        let (mut other, mut other_rx) = queued_app(scope);
        let line = Line {
            nick: "Ada".into(),
            text: "ordinary chat".into(),
            ..Line::default()
        };
        let chat_slots = QUEUE_SIZE - ACTION_SLOTS;
        for _ in 0..chat_slots + 3 {
            app.chat(&line);
        }
        app.invoke("interactive").unwrap();
        other.chat(&line);
        assert!(matches!(
            other_rx.try_recv().unwrap().event,
            Event::Chat { .. }
        ));
        assert!(app.changed());
        let mut entry = Entry::default();
        app.render(&mut entry);
        assert_eq!(entry.missed, 3);

        // Consume one old chat and the interactive event's worth of capacity.
        for _ in 0..2 {
            assert!(
                app.state
                    .lock()
                    .unwrap()
                    .dispatch(&rx.try_recv().unwrap().event)
            );
        }
        app.chat(&line);
        for _ in 0..chat_slots - 2 {
            let queued = rx.try_recv().unwrap();
            assert_eq!(queued.gap_before, 0);
            assert!(app.state.lock().unwrap().dispatch(&queued.event));
        }
        let command = rx.try_recv().unwrap();
        assert!(matches!(command.event, Event::Command { .. }));
        assert_eq!(command.gap_before, 3);
        let recovered = rx.try_recv().unwrap();
        assert!(matches!(recovered.event, Event::Chat { .. }));
        assert_eq!(recovered.gap_before, 0);
        assert!(app.state.lock().unwrap().dispatch(&recovered.event));
        assert!(rx.is_empty());
        let mut recovered_entry = Entry::default();
        app.render(&mut recovered_entry);
        assert_eq!(recovered_entry.missed, 3);

        for _ in 0..chat_slots + 1 {
            app.chat(&line);
        }
        let queued = rx.try_recv().unwrap();
        assert!(app.state.lock().unwrap().dispatch(&queued.event));
        assert!(app.changed());
        for _ in 1..chat_slots {
            let queued = rx.try_recv().unwrap();
            assert!(app.state.lock().unwrap().dispatch(&queued.event));
        }
        assert_eq!(rx.try_recv().unwrap().event, Event::Gap { missed: 1 });
        assert_eq!(app.state.lock().unwrap().status.missed, 4);
    }

    #[test]
    fn revocation_retires_queued_chat_and_rejects_a_late_view() {
        let scope = Scope {
            key: (1, 2),
            network: "Test".into(),
            channel: "#test".into(),
        };
        let other_scope = Scope {
            key: (1, 3),
            ..scope.clone()
        };
        let (app, mut rx) = queued_app(scope.clone());
        let (other, mut other_rx) = queued_app(other_scope.clone());
        let state = Arc::clone(&app.state);
        let mut host = Host::new();
        host.apps.insert("revoked".into(), app);
        host.apps.insert("other".into(), other);
        let line = Line {
            nick: "Ada".into(),
            text: "scoped message".into(),
            ..Line::default()
        };
        host.channel_chat(scope.key, &scope.network, &scope.channel, &line);
        let action = Event::Command {
            input: "draft".into(),
        };
        state
            .lock()
            .unwrap()
            .publish(&action, View::new().draft("Previous draft"));
        assert!(
            host.check_draft("revoked", "Previous draft", &scope)
                .is_ok()
        );
        host.revoke(1, Some(2));
        assert!(
            host.check_draft("revoked", "Previous draft", &scope)
                .is_err()
        );
        assert!(host.invoke("revoked", "").is_err());
        assert!(
            !state
                .lock()
                .unwrap()
                .dispatch(&rx.try_recv().unwrap().event)
        );
        state
            .lock()
            .unwrap()
            .publish(&action, View::new().draft("Late draft"));
        assert!(state.lock().unwrap().view.is_none());
        let status = host.app_status.get("revoked").unwrap();
        assert_eq!(status.missed, 1);
        assert_eq!(status.error.as_deref(), Some("Channel access revoked"));
        let mut restarted = AppState {
            status: status.clone(),
            ..AppState::default()
        };
        assert!(restarted.status.error.is_some());
        restarted.publish(&Event::Open, View::new().line("Running"));
        assert_eq!(restarted.status.missed, 1);
        assert!(restarted.status.error.is_none());
        host.channel_chat(
            other_scope.key,
            &other_scope.network,
            &other_scope.channel,
            &line,
        );
        assert!(matches!(
            other_rx.try_recv().unwrap().event,
            Event::Chat { .. }
        ));
    }

    #[tokio::test]
    async fn native_reply_limits_and_errors_are_payload_free() {
        let event = Event::Command {
            input: "private command".into(),
        };
        for (reply, expected) in [
            (
                b"{\"private chat\":123}\n".to_vec(),
                "Invalid native app reply",
            ),
            (b"\xff\n".to_vec(), "Invalid native app reply"),
            (b"{}".to_vec(), "Incomplete or oversized native app reply"),
            (
                [&b"{}"[..], &vec![b' '; FRAME - 1], b"\n"].concat(),
                "Incomplete or oversized native app reply",
            ),
        ] {
            let mut output = BufReader::new(reply.as_slice());
            let error = native_call(&mut tokio::io::sink(), &mut output, &event, NATIVE_DEADLINE)
                .await
                .unwrap_err();
            assert_eq!(error, expected);
        }
        let reply = [&b"{}"[..], &vec![b' '; FRAME - 2], b"\n"].concat();
        let mut output = BufReader::new(reply.as_slice());
        assert_eq!(
            native_call(&mut tokio::io::sink(), &mut output, &event, NATIVE_DEADLINE)
                .await
                .unwrap(),
            View::new(),
        );
        let sanitized = checked_view(View::new().line("Hello\u{202e}\x1bworld"), false).unwrap();
        assert_eq!(sanitized.lines, ["Hello  world"]);
    }

    #[tokio::test]
    async fn native_deadline_covers_both_a_stuck_write_and_a_stuck_reply() {
        let (_reader, mut blocked_write) = tokio::io::duplex(1);
        let (_writer, stalled_reply) = tokio::io::duplex(1);
        let deadline = Duration::from_millis(20);
        let expected = "Native app exceeded its three-second deadline";
        let mut empty_reply = BufReader::new(&b""[..]);
        assert_eq!(
            native_call(&mut blocked_write, &mut empty_reply, &Event::Open, deadline)
                .await
                .unwrap_err(),
            expected
        );
        let mut stalled_reply = BufReader::new(stalled_reply);
        assert_eq!(
            native_call(
                &mut tokio::io::sink(),
                &mut stalled_reply,
                &Event::Open,
                deadline
            )
            .await
            .unwrap_err(),
            expected
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancellation_stops_a_native_process_waiting_for_its_reply() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let mut cmd = Command::new(windows.join("System32").join("cmd.exe"));
        cmd.args(["/D", "/Q", "/C"])
            .raw_arg("(set /p request= & echo {} & set /p request= & set /p request=)");
        let guest = Guest::Native(Box::new(Native::spawn(cmd).unwrap()));
        let (tx, rx) = mailbox::channel(QUEUE_SIZE);
        let (cancel, cancelled) = oneshot::channel();
        let state = Arc::new(Mutex::new(AppState {
            queued_chat: 2,
            ..AppState::default()
        }));
        let worker_state = Arc::clone(&state);
        let worker = tokio::spawn(async move {
            supervise(
                guest,
                false,
                rx,
                &worker_state,
                cancelled,
                Duration::from_secs(10),
            )
            .await;
        });
        let queued_chat = || Event::Chat {
            nick: "Ada".into(),
            text: "hello".into(),
            highlight: false,
        };
        tx.try_send(queued_chat().into()).ok().unwrap();
        timeout(NATIVE_DEADLINE, async {
            while state.lock().unwrap().queued_chat != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tx.try_send(queued_chat().into()).ok().unwrap();
        state.lock().unwrap().stop(Some("Channel access revoked"));
        cancel.send(()).unwrap();
        timeout(Duration::from_secs(2), worker)
            .await
            .unwrap()
            .unwrap();
        let state = state.lock().unwrap();
        assert!(tx.is_closed());
        assert!(state.view.is_none());
        assert_eq!(state.status.missed, 1);
        assert_eq!(
            state.status.error.as_deref(),
            Some("Channel access revoked")
        );
    }

    #[test]
    fn drafts_require_consent_and_are_literal_single_lines() {
        assert!(checked_view(View::new().draft("Hello"), false).is_err());
        for input in [
            "",
            "  /join #other",
            "/quit",
            "hi\r\nhello",
            "\u{202e}hey",
            "\x01ACTION hello\x01",
        ] {
            assert!(checked_view(View::new().draft(input), true).is_err());
        }
        assert!(checked_view(View::new().draft("é".repeat(176)), true).is_err());
        assert!(checked_view(View::new().draft("é".repeat(175)), true).is_ok());
    }

    #[test]
    fn granted_subscriptions_expose_only_their_own_event_shape() {
        let scope = Scope {
            key: (1, 2),
            network: "local".into(),
            channel: "#dock".into(),
        };
        let (mut quiz, mut requests) = queued_app(scope.clone());
        quiz.read = false;
        quiz.commands = true;
        let (mut traffic, mut counts) = queued_app(scope.clone());
        traffic.read = false;
        traffic.activity = true;
        let mut host = Host::new();
        host.apps.insert("quiz".into(), quiz);
        host.apps.insert("traffic".into(), traffic);
        for text in [
            "other chat",
            "!quizbot A",
            " !quiz B",
            "!quiz\tA",
            "!quiz \x02A",
            "!quiz  B",
        ] {
            let line = Line {
                nick: "Avery".into(),
                text: text.into(),
                highlight: true,
                ..Line::default()
            };
            host.channel_chat(scope.key, "different", "#dock", &line);
            host.channel_chat(scope.key, "local", "#elsewhere", &line);
            host.channel_chat(scope.key, "local", "#dock", &line);
            assert_eq!(
                counts.try_recv().unwrap().event,
                Event::Activity {
                    kind: "message".into()
                }
            );
        }
        assert_eq!(
            requests.try_recv().unwrap().event,
            Event::Request {
                nick: "Avery".into(),
                input: "B".into()
            }
        );
        assert!(requests.try_recv().is_err());
        assert!(counts.try_recv().is_err());
        assert_eq!(request_for("quiz", "!quiz"), Some(""));
        assert_eq!(
            request_for("quiz", &format!("!quiz {}", "x".repeat(MAX_TEXT_BYTES + 1))),
            None
        );
    }

    #[test]
    fn traffic_gap_warning_fits_the_view_and_reset_clears_it() {
        let mut app = Wasm::load(Path::new("plugins/traffic/traffic.wat")).unwrap();
        let view = app.call(&Event::Gap { missed: 1 }).unwrap();
        let view = checked_view(view, false).unwrap();
        assert!(view.lines.last().unwrap().starts_with("Incomplete:"));
        let reset = app
            .call(&Event::Action {
                label: "Reset".into(),
            })
            .unwrap();
        assert_eq!(reset.lines.last().unwrap(), "Cap: 999");
    }

    #[test]
    fn channel_permissions_are_versioned_and_native_requires_explicit_path() {
        let manifest = include_str!("../../plugins/pulse/plugin.toml");
        for bad in [
            manifest.replace("channel.read", "demo.channel-chat"),
            manifest.replace("channel.read", "channel.draft"),
            manifest.replace("channel.draft", "channel.commands"),
            manifest.replace("channel.draft", "channel.send"),
            manifest.replace("version = 3", "version = 2"),
            manifest.replace("pulse.wat", "../poll.exe"),
        ] {
            assert!(Manifest::parse(&bad, "pulse").is_err());
        }
        let spec = Spec::new(Path::new("plugins/poll/poll.exe"), &[Permission::Read]);
        assert!(spec.native && !spec.approved);
        let mac_spec = Spec::new(Path::new("plugins/poll/poll"), &[Permission::Read]);
        assert!(mac_spec.native && !mac_spec.approved);
        let mac_manifest = manifest.replace("pulse.wat", "pulse");
        assert!(Manifest::parse(&mac_manifest, "pulse").is_ok());
        let bad_ext = manifest.replace("pulse.wat", "pulse.sh");
        assert!(Manifest::parse(&bad_ext, "pulse").is_err());
    }

    #[test]
    fn native_demo_manifests_match_the_host_contract() {
        for (id, text) in [
            ("poll", include_str!("../../sdk/poll.toml")),
            ("spark", include_str!("../../sdk/spark.toml")),
            ("beacon", include_str!("../../sdk/beacon/plugin.toml")),
            ("duet", include_str!("../../demos/duet/plugin.toml")),
        ] {
            let manifest = Manifest::parse(text, id).unwrap();
            assert_eq!(manifest.component, format!("{id}.exe"));
            assert_eq!(
                manifest.permissions.contains(&Permission::Read),
                matches!(id, "poll" | "spark")
            );
        }
    }

    #[test]
    fn pulse_indicates_a_gap_and_resets() {
        let mut app = Wasm::load(Path::new("plugins/pulse/pulse.wat")).unwrap();
        let incomplete = app.call(&Event::Gap { missed: 42 }).unwrap();
        assert!(incomplete.lines.last().unwrap().contains("missed"));
        let reset = app
            .call(&Event::Action {
                label: "Reset".into(),
            })
            .unwrap();
        assert_eq!(reset.lines.len(), 4);
        assert_eq!(reset.lines[1], "Messages: 000");
    }
}
