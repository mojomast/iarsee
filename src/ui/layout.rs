use super::{Floating, Iarsee};
use crate::{
    plugins::unsafe_display_char,
    profiles,
    workspace::{Key, Workspace},
};
use gpui_kit::{App, Bounds, Context, Pixels, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

const DATA: &str = "data";
const FILE: &str = "workspace-layout.json";
const VERSION: u8 = 1;
const MAX_BYTES: usize = 8192;
const WRITE_INTERVAL: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct Layout {
    loaded: bool,
    current: Option<Snapshot>,
    written: Option<Snapshot>,
    restore: Option<Restore>,
    next_write: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    primary: Pane,
    secondary: Option<Pane>,
    swapped: bool,
    ratio: f32,
    floating: Option<Rect>,
    window: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum Pane {
    Lab {
        channel: Option<String>,
    },
    Live {
        endpoint: String,
        tls: bool,
        channel: Option<String>,
    },
    Unavailable,
}

struct Restore {
    live: [bool; 2],
    waiting: [bool; 2],
    initial: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    fn valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f32::is_finite)
            && self.width > 0.
            && self.height > 0.
    }

    fn fit(self, area: Self, min_width: f32, min_height: f32) -> Self {
        let width = self.width.clamp(min_width.min(area.width), area.width);
        let height = self.height.clamp(min_height.min(area.height), area.height);
        Self {
            x: self.x.clamp(area.x, area.x + area.width - width),
            y: self.y.clamp(area.y, area.y + area.height - height),
            width,
            height,
        }
    }

    fn overlap(self, other: Self) -> f32 {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        width.max(0.) * height.max(0.)
    }
}

impl From<Bounds<Pixels>> for Rect {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        }
    }
}

impl From<Rect> for Bounds<Pixels> {
    fn from(rect: Rect) -> Self {
        Self {
            origin: point(px(rect.x), px(rect.y)),
            size: size(px(rect.width), px(rect.height)),
        }
    }
}

impl From<&Floating> for Rect {
    fn from(panel: &Floating) -> Self {
        Self {
            x: panel.x,
            y: panel.y,
            width: panel.width,
            height: panel.height,
        }
    }
}

fn safe_channel(channel: &str) -> bool {
    (2..=200).contains(&channel.len())
        && channel.starts_with(['#', '&', '+', '!'])
        && !channel
            .chars()
            .any(|c| c.is_whitespace() || unsafe_display_char(c) || matches!(c, ':' | ','))
}

fn safe_endpoint(endpoint: &str) -> bool {
    let Some((host, port)) = endpoint.rsplit_once(':') else {
        return false;
    };
    let valid_host = if let Some(host) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        profiles::ipv6_host(host).is_some()
    } else {
        (1..=253).contains(&host.len())
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    };
    valid_host && port.parse::<u16>().is_ok_and(|n| n != 0)
}

impl Pane {
    fn capture(ws: &Workspace, key: Key) -> Self {
        let link = &ws.links[key.0];
        let channel = if key.1 == 0 {
            None
        } else {
            let name = &ws.buffer(key).name;
            if !safe_channel(name) || link.session.channel_target(name) != Some(name) {
                return Self::Unavailable;
            }
            Some(name.clone())
        };
        if key.0 == 0 {
            Self::Lab { channel }
        } else if safe_endpoint(&link.endpoint) {
            Self::Live {
                endpoint: link.endpoint.clone(),
                tls: link.tls,
                channel,
            }
        } else {
            Self::Unavailable
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::Lab { channel } => channel.as_deref().is_none_or(safe_channel),
            Self::Live {
                endpoint, channel, ..
            } => safe_endpoint(endpoint) && channel.as_deref().is_none_or(safe_channel),
            Self::Unavailable => true,
        }
    }

    fn live(&self) -> bool {
        matches!(self, Self::Live { .. })
    }

    fn resolve(&self, ws: &Workspace) -> Option<Key> {
        let (network, channel) = match self {
            Self::Lab { channel } => (0, channel),
            Self::Live {
                endpoint,
                tls,
                channel,
            } => {
                let network = ws
                    .links
                    .iter()
                    .enumerate()
                    .skip(1)
                    .find(|(_, link)| {
                        link.endpoint == *endpoint
                            && link.tls == *tls
                            && link.session.online
                            && link.running()
                    })?
                    .0;
                (network, channel)
            }
            Self::Unavailable => return None,
        };
        let buffer = match channel {
            Some(name) => ws.links[network].session.find(name)?,
            None => 0,
        };
        let key = (network, buffer);
        (!ws.hidden.contains(&key) && (network == 0 || buffer == 0 || ws.channel_joined(key)))
            .then_some(key)
    }
}

impl Snapshot {
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let state: Self = serde_json::from_slice(bytes).ok()?;
        (state.version == VERSION
            && state.primary.valid()
            && state.secondary.as_ref().is_none_or(Pane::valid)
            && state.ratio.is_finite()
            && state.window.is_none_or(Rect::valid)
            && state.floating.is_none_or(Rect::valid))
        .then_some(state)
    }
}

impl Restore {
    fn new(saved: &Snapshot) -> Self {
        let live = [
            saved.primary.live(),
            saved.secondary.as_ref().is_some_and(Pane::live),
        ];
        Self {
            live,
            waiting: live,
            initial: true,
        }
    }

    fn advance(&mut self, available: [Option<Key>; 2]) -> bool {
        let mut changed = std::mem::take(&mut self.initial);
        for ((waiting, live), key) in self.waiting.iter_mut().zip(self.live).zip(available) {
            let still_waiting = live && key.is_none();
            changed |= *waiting && !still_waiting;
            *waiting = still_waiting;
        }
        changed
    }
}

impl Iarsee {
    pub(super) fn layout_enabled(&self) -> bool {
        self.layout.current.is_some()
    }

    pub(super) fn toggle_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layout.load();
        let result = if self.layout_enabled() {
            remove_layout().map(|()| {
                self.layout.current = None;
                self.layout.written = None;
                self.layout.restore = None;
                self.layout.next_write = None;
                "Workspace layout restoration off. Saved layout removed."
            })
        } else {
            let snapshot = self.capture_layout(window);
            write_layout(&snapshot).map(|()| {
                self.layout.current = Some(snapshot.clone());
                self.layout.written = Some(snapshot);
                "Workspace layout restoration on."
            })
        };
        self.ws.alert = result
            .map(str::to_owned)
            .unwrap_or_else(|error| format!("Could not update workspace layout: {error}"));
        cx.notify();
    }

    // Run after Workspace::tick and the normal active-pane change handling.
    pub(super) fn layout_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layout.load();
        let Some(saved) = self.layout.current.as_ref() else {
            return;
        };
        if let Some(restore) = &mut self.layout.restore
            && self.overlay.is_none()
            && !self.resizing
            && self
                .floating
                .as_ref()
                .is_none_or(|panel| panel.drag.is_none())
        {
            let available = [
                saved.primary.resolve(&self.ws),
                saved
                    .secondary
                    .as_ref()
                    .and_then(|pane| pane.resolve(&self.ws)),
            ];
            let apply = restore.advance(available);
            if !restore.waiting.into_iter().any(|waiting| waiting) {
                self.layout.restore = None;
            }
            if apply {
                let saved = saved.clone();
                self.apply_layout(&saved, available, window, cx);
            }
        }

        let mut snapshot = self.capture_layout(window);
        if let Some(saved) = &self.layout.current {
            // Keep unresolved selections across another restart, even if the user
            // closes the client after connecting but before all rejoins finish.
            if self.layout.restore.is_some() {
                snapshot = Snapshot {
                    window: snapshot.window.or(saved.window),
                    ..saved.clone()
                };
            } else {
                snapshot.window = snapshot.window.or(saved.window);
            }
        }
        self.layout.current = Some(snapshot);
        let now = Instant::now();
        if self.layout.next_write.is_none_or(|next| now >= next) {
            self.layout.next_write = Some(now + WRITE_INTERVAL);
            if let Err(error) = self.layout.flush() {
                self.layout.next_write = Some(now + Duration::from_secs(5));
                self.ws.alert = format!("Could not save workspace layout: {error}");
                cx.notify();
            }
        }
    }

    fn capture_layout(&self, window: &Window) -> Snapshot {
        Snapshot {
            version: VERSION,
            primary: Pane::capture(&self.ws, self.ws.active),
            secondary: self.ws.other.map(|key| Pane::capture(&self.ws, key)),
            swapped: self.ws.other.is_some() && self.swapped,
            ratio: self.split_ratio.clamp(0.28, 0.72),
            floating: self
                .ws
                .other
                .and(self.floating.as_ref())
                .map(Rect::from)
                .filter(|r| r.valid()),
            window: match window.window_bounds() {
                WindowBounds::Windowed(bounds) => Some(Rect::from(bounds)).filter(|r| r.valid()),
                _ => None,
            },
        }
    }

    fn apply_layout(
        &mut self,
        saved: &Snapshot,
        [primary, secondary]: [Option<Key>; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.ws.active;
        let primary = primary.unwrap_or(old);
        // Set the selection without swapping it with the previous companion.
        self.ws.other = None;
        if primary != old {
            self.ws.select(primary);
            self.switched(old, window, cx);
        }
        if saved.secondary.is_some() {
            self.ws.other = secondary.filter(|&key| key != primary);
            if self.ws.other.is_none() {
                self.ws.split();
            }
        }
        self.swapped = self.ws.other.is_some() && saved.swapped;
        self.split_ratio = saved.ratio.clamp(0.28, 0.72);
        self.floating = self.ws.other.and(saved.floating).map(|panel| {
            // The renderer also clamps against the animated member-sidebar width.
            let view = window.viewport_size();
            let width = f32::from(view.width);
            let members =
                if self.ws.members && width > 1170. && !self.ws.buffer(primary).users.is_empty() {
                    self.member_width()
                } else {
                    0.
                };
            let area = Rect {
                x: 0.,
                y: 0.,
                width: (width - self.sidebar_width() - members - 12.).max(1.),
                height: (f32::from(view.height) - 160.).max(198.),
            };
            let panel = panel.fit(area, 270., 198.);
            Floating {
                x: panel.x,
                y: panel.y,
                width: panel.width,
                height: panel.height,
                drag: None,
            }
        });
        cx.notify();
    }
}

/// Read before opening the window so startup never briefly shows an off-screen position.
pub(crate) fn startup_bounds(cx: &App) -> Option<Bounds<Pixels>> {
    let wanted = read_layout()?.window?;
    let display = cx
        .displays()
        .into_iter()
        .map(|display| Rect::from(display.bounds()))
        .filter(|area| area.valid() && wanted.overlap(*area) > 0.)
        .max_by(|left, right| wanted.overlap(*left).total_cmp(&wanted.overlap(*right)));
    if let Some(display) = display {
        return Some(wanted.fit(display, 820., 550.).into());
    }
    let display = Rect::from(cx.primary_display()?.bounds());
    if !display.valid() {
        return None;
    }
    let mut rect = wanted.fit(display, 820., 550.);
    rect.x = display.x + (display.width - rect.width) / 2.;
    rect.y = display.y + (display.height - rect.height) / 2.;
    Some(rect.into())
}

impl Layout {
    fn load(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.current = read_layout();
            self.written = self.current.clone();
            self.restore = self.current.as_ref().map(Restore::new);
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.current != self.written
            && let Some(state) = &self.current
        {
            write_layout(state)?;
            self.written = Some(state.clone());
        }
        Ok(())
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

fn redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject all reparse points, including junctions and redirected files.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn layout_path(create: bool) -> io::Result<PathBuf> {
    // Unit tests never inspect or modify the workspace's saved layout.
    if cfg!(test) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let data = Path::new(DATA);
    if create
        && let Err(error) = fs::create_dir(data)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let metadata = fs::symlink_metadata(data)?;
    if !metadata.is_dir() || redirected(&metadata) {
        return Err(io::Error::other("data must be a local directory"));
    }
    let path = data.join(FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || redirected(&metadata) => {
            Err(io::Error::other("layout must be a regular local file"))
        }
        Ok(_) => Ok(path),
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error),
    }
}

fn read_layout() -> Option<Snapshot> {
    let path = layout_path(false).ok()?;
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Snapshot::decode(&bytes)
}

fn write_layout(snapshot: &Snapshot) -> io::Result<()> {
    let bytes = serde_json::to_vec(snapshot)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("layout exceeds its size limit"));
    }
    let path = layout_path(true)?;
    static SEQUENCE: AtomicU32 = AtomicU32::new(0);
    let sibling = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&sibling)?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&sibling, path));
    if result.is_err() {
        let _ = fs::remove_file(sibling);
    }
    result
}

fn remove_layout() -> io::Result<()> {
    match layout_path(false).and_then(fs::remove_file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot {
            version: VERSION,
            primary: Pane::Live {
                endpoint: "[2001:db8::1]:6697".into(),
                tls: true,
                channel: Some("#music".into()),
            },
            secondary: Some(Pane::Live {
                endpoint: "irc.example:6697".into(),
                tls: true,
                channel: Some("#talk".into()),
            }),
            swapped: true,
            ratio: 0.35,
            floating: Some(Rect {
                x: 700.,
                y: 200.,
                width: 448.,
                height: 350.,
            }),
            window: None,
        }
    }

    #[test]
    fn round_trips_layout_and_rejects_unrecognized_data() {
        let mut snapshot = sample();
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        assert_eq!(Snapshot::decode(&bytes), Some(snapshot.clone()));
        assert!(Snapshot::decode(&vec![b' '; MAX_BYTES + 1]).is_none());
        let mut value = serde_json::to_value(&snapshot).unwrap();
        value["draft"] = "private message".into();
        assert!(Snapshot::decode(&serde_json::to_vec(&value).unwrap()).is_none());
        snapshot.version += 1;
        assert!(Snapshot::decode(&serde_json::to_vec(&snapshot).unwrap()).is_none());
    }

    #[test]
    fn target_fields_cannot_contain_credentials_commands_or_channel_keys() {
        assert!(!safe_endpoint("user:secret@irc.example:6697"));
        assert!(!safe_endpoint("irc.example:0"));
        assert!(safe_endpoint("[::1]:6697"));
        for name in [
            "/msg bot password",
            "nickname",
            "#music key",
            "#music,#other",
            "#music\r\nJOIN",
        ] {
            assert!(!safe_channel(name));
        }
    }

    #[test]
    fn late_panes_trigger_restore_once_in_either_order() {
        for first in 0..2 {
            let mut recovery = Restore::new(&sample());
            assert!(recovery.advance([None, None]));
            assert!(!recovery.advance([None, None]));
            let mut available = [None, None];
            available[first] = Some((first + 1, 2));
            assert!(recovery.advance(available));
            assert!(!recovery.advance(available));
            available[1 - first] = Some((2 - first, 3));
            assert!(recovery.advance(available));
            assert_eq!(recovery.waiting, [false, false]);
        }
    }

    #[test]
    fn a_pane_that_disconnects_during_recovery_can_rejoin_again() {
        let mut recovery = Restore::new(&sample());
        assert!(recovery.advance([Some((1, 2)), None]));
        assert!(recovery.advance([None, Some((2, 3))]));
        assert_eq!(recovery.waiting, [true, false]);
        assert!(recovery.advance([Some((1, 2)), Some((2, 3))]));
        assert_eq!(recovery.waiting, [false, false]);
    }

    #[test]
    fn fits_both_inset_panels_and_small_or_negative_origin_monitors() {
        let wanted = Rect {
            x: 2000.,
            y: 500.,
            width: 2000.,
            height: 800.,
        };
        let display = Rect {
            x: -800.,
            y: -100.,
            width: 800.,
            height: 480.,
        };
        assert_eq!(wanted.fit(display, 820., 550.), display);
        let panel = Rect {
            x: -20.,
            y: 600.,
            width: 250.,
            height: 50.,
        };
        let area = Rect {
            x: 0.,
            y: 0.,
            width: 480.,
            height: 400.,
        };
        assert_eq!(
            panel.fit(area, 270., 198.),
            Rect {
                x: 0.,
                y: 202.,
                width: 270.,
                height: 198.
            },
        );
    }
}
