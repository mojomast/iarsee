//! v3: a private event queue and runtime per app. Grants and output handles
//! belong to one instance; disabling it drops both immediately.
use super::*;
use iarsee_sdk::{Event, View};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc as mailbox,
};

const FRAME: usize = 16 * 1024;
const APP_FUEL: u64 = 2_000_000;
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
    pub read: bool,
    pub draft: bool,
}

impl Spec {
    pub(super) fn new(path: &Path, permissions: &[Permission]) -> Self {
        let native = !path
            .extension()
            .is_some_and(|ext| ext == "wasm" || ext == "wat");
        let approved = !native || native_path(path).is_ok();
        Self {
            path: path.into(),
            native,
            approved,
            read: permissions.contains(&Permission::Read),
            draft: permissions.contains(&Permission::Draft),
        }
    }

    pub fn scoped(&self) -> bool {
        self.read || self.draft
    }
}

// Never infer native authorization from a manifest, a chat message or a stored preference.
fn native_path(path: &Path) -> Result<PathBuf> {
    let denied = crate::platform::native_denied_message();
    let absolute = std::path::absolute(path).map_err(|_| denied)?;
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if !args
        .windows(2)
        .any(|pair| pair[0] == "--native-app" && Path::new(&pair[1]) == absolute)
    {
        return Err(denied.into());
    }
    for dir in absolute.ancestors().take(3) {
        if is_link(&fs::symlink_metadata(dir).map_err(|_| denied)?) {
            return Err(denied.into());
        }
    }
    if !crate::platform::is_executable_file(&absolute) {
        return Err(denied.into());
    }
    Ok(absolute)
}

impl Host {
    pub fn start_app(&mut self, id: &str, scope: Option<Scope>) -> Result<()> {
        let spec = self
            .catalog
            .borrow()
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.app.clone())
            .ok_or("App not found")?;
        if self.apps.contains_key(id) {
            return Err("Disable this app before changing its grant.".into());
        }
        if !spec.approved {
            return Err("Native app locked. See sdk/README.md.".into());
        }
        if spec.scoped() != scope.is_some() {
            return Err("Select an active channel first.".into());
        }
        self.apps.insert(id.into(), App::start(spec, scope)?);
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
        self.apps.retain(|_, app| {
            !app.scope
                .as_ref()
                .is_some_and(|s| s.key.0 == network && buffer.is_none_or(|b| s.key.1 == b))
        });
    }

    pub fn channel_chat(&mut self, key: (usize, usize), network: &str, channel: &str, line: &Line) {
        if line.kind != Kind::Chat
            || line.nick.is_empty()
            || line.nick.len() > 128
            || line.text.starts_with('\x01')
        {
            return;
        }
        for app in self.apps.values_mut() {
            if !app.read
                || !app
                    .scope
                    .as_ref()
                    .is_some_and(|s| s.key == key && s.network == network && s.channel == channel)
            {
                continue;
            }
            app.flush_gap();
            // Leave room for user actions even during a burst of chat.
            if app.tx.capacity() <= 4
                || app
                    .tx
                    .try_send(Event::Chat {
                        nick: line.nick.clone(),
                        text: line.text[..line.text.floor_char_boundary(MAX_TEXT_BYTES)].into(),
                        highlight: line.highlight,
                    })
                    .is_err()
            {
                app.missed = app.missed.saturating_add(1);
            }
        }
    }

    pub fn check_draft(&self, id: &str, expected: &str, active: &Scope) -> Result<()> {
        let app = self.apps.get(id).ok_or("App disabled")?;
        if app.scope.as_ref() != Some(active)
            || app.tx.is_closed()
            || !app
                .output
                .borrow()
                .as_ref()
                .is_ok_and(|view| view.draft.as_deref() == Some(expected))
        {
            return Err("Draft changed or channel is no longer selected.".into());
        }
        Ok(())
    }
}

pub(super) struct App {
    tx: mailbox::Sender<Event>,
    output: watch::Receiver<Result<View>>,
    scope: Option<Scope>,
    read: bool,
    missed: u64,
}

impl App {
    fn start(spec: Spec, scope: Option<Scope>) -> Result<Self> {
        let (tx, rx) = mailbox::channel(QUEUE_SIZE);
        let (output, views) = watch::channel(Ok(View::new().line("Starting app…")));
        let read = spec.read;
        thread::Builder::new()
            .name("iarsee-app".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|rt| {
                        rt.block_on(async {
                            tokio::select! {
                                biased;
                                _=output.closed()=>Ok(()),
                                result=run(spec,rx,&output)=>result,
                            }
                        })
                    });
                if let Err(error) = result {
                    let _ = output.send_replace(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            output: views,
            scope,
            read,
            missed: 0,
        })
    }
    pub(super) fn render(&self, entry: &mut Entry) {
        if let Ok(view) = &*self.output.borrow() {
            entry.panel = view.lines.clone();
            entry.draft = view.draft.clone();
            entry.enabled = true;
            entry.scope = self.scope.clone();
        }
    }
    pub(super) fn changed(&mut self) -> bool {
        self.flush_gap();
        let changed = self.output.has_changed().unwrap_or(true);
        if changed {
            self.output.borrow_and_update();
        }
        changed
    }
    pub(super) fn failure(&self) -> Option<String> {
        self.output
            .borrow()
            .as_ref()
            .err()
            .cloned()
            .or_else(|| self.tx.is_closed().then(|| "worker exited".into()))
    }
    fn flush_gap(&mut self) {
        if self.missed > 0
            && self.tx.capacity() > 4
            && self
                .tx
                .try_send(Event::Gap {
                    missed: self.missed,
                })
                .is_ok()
        {
            self.missed = 0;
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
        self.tx
            .try_send(event)
            .map_err(|_| "App unavailable or busy. Try again.".into())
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
            || text.is_empty()
            || text.len() > 350
            || text.trim_start().starts_with('/')
            || text.chars().any(char::is_control)
            || text.contains(['\u{061c}', '\u{200e}', '\u{200f}'])
            || text
                .chars()
                .any(|c| matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
    {
        return Err("Invalid or unauthorized draft".into());
    }
    Ok(view)
}

async fn run(
    spec: Spec,
    mut rx: mailbox::Receiver<Event>,
    output: &watch::Sender<Result<View>>,
) -> Result<()> {
    let mut guest = if spec.native {
        Guest::Native(Box::new(Native::start(&spec.path)?))
    } else {
        Guest::Wasm(Wasm::load(&spec.path).map_err(|e| format!("{e:#}"))?)
    };
    let mut event = Event::Open;
    loop {
        if output.is_closed() {
            return Ok(());
        }
        let view = match &mut guest {
            Guest::Native(app) => tokio::time::timeout(Duration::from_secs(3), app.call(&event))
                .await
                .map_err(|_| "Native app exceeded its three-second deadline")?
                .map_err(|e| e.to_string())?,
            Guest::Wasm(app) => app.call(&event).map_err(|e| format!("{e:#}"))?,
        };
        let interactive = matches!(event, Event::Command { .. } | Event::Action { .. });
        let mut view = checked_view(view, spec.draft && interactive)?;
        if matches!(event, Event::Chat { .. } | Event::Gap { .. }) {
            view.draft = output.borrow().as_ref().ok().and_then(|v| v.draft.clone());
        }
        let _ = output.send_replace(Ok(view));
        let next = match &mut guest {
            Guest::Native(app) => tokio::select! {
                ev=rx.recv()=>ev,
                _=app.child.wait()=>return Err("Native app exited".into()),
            },
            Guest::Wasm(_) => rx.recv().await,
        };
        let Some(next) = next else { return Ok(()) };
        event = next;
    }
}

enum Guest {
    Native(Box<Native>),
    Wasm(Wasm),
}
type OnEvent = TypedFunc<(String, String, String, bool), ((String, Option<String>),)>;
struct Wasm {
    store: Store<StoreLimits>,
    handler: OnEvent,
}

impl Wasm {
    fn load(path: &Path) -> wasmtime::Result<Self> {
        let bytes = read_bounded(path, 4 * 1024 * 1024).map_err(wasmtime::Error::msg)?;
        let (mut store, instance) =
            Plugin::instantiate(&engine()?, &bytes, 16 * 1024 * 1024, APP_FUEL)?;
        let handler = instance.get_typed_func(&mut store, "on-event")?;
        Ok(Self { store, handler })
    }
    fn call(&mut self, event: &Event) -> wasmtime::Result<View> {
        let (kind, value, author, highlight) = match event {
            Event::Open => ("open", String::new(), "", false),
            Event::Command { input } => ("command", input.clone(), "", false),
            Event::Action { label } => ("action", label.clone(), "", false),
            Event::Chat {
                nick,
                text,
                highlight,
            } => ("chat", text.clone(), nick.as_str(), *highlight),
            Event::Gap { missed } => ("gap", missed.to_string(), "", false),
        };
        self.store.set_fuel(APP_FUEL)?;
        let ((text, draft),) = self.handler.call(
            &mut self.store,
            (kind.into(), value, author.into(), highlight),
        )?;
        self.handler.post_return(&mut self.store)?;
        Ok(View {
            lines: text.lines().take(9).map(str::to_owned).collect(),
            draft,
        })
    }
}

struct Native {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Native {
    fn start(path: &Path) -> Result<Self> {
        let exe = native_path(path)?;
        let mut cmd = Command::new(&exe);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = cmd
            .current_dir(exe.parent().ok_or("Invalid app path")?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        let input = child.stdin.take().ok_or("Missing app input")?;
        let output = BufReader::new(child.stdout.take().ok_or("Missing app output")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }
    async fn call(&mut self, event: &Event) -> io::Result<View> {
        let mut request = serde_json::to_vec(event)?;
        if request.len() > FRAME {
            return Err(io::Error::other("Event too large"));
        }
        request.push(b'\n');
        self.input.write_all(&request).await?;
        self.input.flush().await?;
        let mut reply = Vec::new();
        (&mut self.output)
            .take((FRAME + 1) as u64)
            .read_until(b'\n', &mut reply)
            .await?;
        if reply.pop() != Some(b'\n') {
            return Err(io::Error::other("Incomplete or oversized app reply"));
        }
        Ok(serde_json::from_slice(&reply)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn channel_permissions_are_versioned_and_native_requires_explicit_path() {
        let manifest = include_str!("../../plugins/pulse/plugin.toml");
        for bad in [
            manifest.replace("channel.read", "demo.channel-chat"),
            manifest.replace("channel.read", "channel.draft"),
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
