//! User-only theme overrides. Bundled theme packs are never modified.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read};

const FILE: &str = "desktop-theme.json";
const WIDGET_FILE: &str = "desktop-widgets.json";
const MAX_BYTES: usize = 16 * 1024;
const WIDGET_WIDTH: f32 = 180.;
const WIDGET_HEIGHT: f32 = 72.;
const FIELDS: &[(&str, &str)] = &[
    ("bg", "Background"),
    ("surface", "Surface"),
    ("raised", "Raised"),
    ("border", "Border"),
    ("text", "Text"),
    ("muted", "Muted text"),
    ("accent", "Accent"),
    ("secondary", "Secondary"),
    ("danger", "Danger"),
    ("warning", "Warning"),
    ("nick", "First nickname color"),
];

#[derive(Clone, Copy)]
pub(super) enum Action {
    Select(usize),
    Save,
    Reset,
    ToggleUnread,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WidgetSettings {
    version: u8,
    unread: bool,
    x: f32,
    y: f32,
}

impl Default for WidgetSettings {
    fn default() -> Self {
        Self {
            version: 1,
            unread: false,
            x: 20.,
            y: 90.,
        }
    }
}

impl WidgetSettings {
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let settings: Self = serde_json::from_slice(bytes).ok()?;
        (settings.version == 1
            && settings.x.is_finite()
            && settings.y.is_finite()
            && (0. ..=100_000.).contains(&settings.x)
            && (0. ..=100_000.).contains(&settings.y))
        .then_some(settings)
    }
}

fn widget_geometry(x: f32, y: f32, width: f32, height: f32) -> (f32, f32, f32, f32) {
    let width = width.max(0.);
    let height = height.max(0.);
    let w = WIDGET_WIDTH.min(width);
    let h = WIDGET_HEIGHT.min(height);
    (x.clamp(0., width - w), y.clamp(0., height - h), w, h)
}

fn read_user_file(name: &str) -> Option<Vec<u8>> {
    let path = crate::platform::data_dir().join(name);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || redirected(&metadata) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_BYTES).then_some(bytes)
}

fn redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn write_user_file(name: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_BYTES {
        return Err("settings are too large".into());
    }
    let dir = crate::platform::data_dir();
    crate::platform::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    match fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() || redirected(&m) => {
            return Err("settings must be a regular file".into());
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    fs::write(path, bytes).map_err(|e| e.to_string())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    theme: String,
    overrides: serde_json::Map<String, serde_json::Value>,
}

impl Saved {
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let saved: Self = serde_json::from_slice(bytes).ok()?;
        (saved.version == 1 && !saved.theme.is_empty() && saved.theme.len() <= 256).then_some(saved)
    }
}

fn parse_color(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.len() != 7
        || !value.starts_with('#')
        || !value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return None;
    }
    u32::from_str_radix(&value[1..], 16).ok()
}

fn field_color(theme: &Theme, field: usize) -> u32 {
    match field {
        0 => theme.bg,
        1 => theme.surface,
        2 => theme.raised,
        3 => theme.border,
        4 => theme.text,
        5 => theme.muted,
        6 => theme.accent,
        7 => theme.secondary,
        8 => theme.danger,
        9 => theme.warning,
        _ => theme.nicks.first().copied().unwrap_or(theme.accent),
    }
}

pub(super) struct Desktop {
    color: Entity<InputState>,
    field: usize,
    base: String,
    overrides: serde_json::Map<String, serde_json::Value>,
    status: String,
    changing: bool,
    widget: WidgetSettings,
    drag: Option<(f32, f32)>,
}

impl Desktop {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let color = cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB"));
        cx.subscribe_in(&color, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change)
                && !this.desktop.changing
                && this.overlay == Some(Overlay::Desktop)
            {
                this.desktop_preview(cx);
            }
        })
        .detach();
        Self {
            color,
            field: 0,
            base: String::new(),
            overrides: Default::default(),
            status: String::new(),
            changing: false,
            widget: read_user_file(WIDGET_FILE)
                .and_then(|bytes| WidgetSettings::decode(&bytes))
                .unwrap_or_default(),
            drag: None,
        }
    }
}

impl Iarsee {
    fn desktop_set_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = format!("#{:06X}", field_color(&self.ws.theme, self.desktop.field));
        self.desktop.changing = true;
        self.desktop
            .color
            .update(cx, |s, cx| s.set_value(value, window, cx));
        self.desktop.changing = false;
    }

    pub(super) fn open_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.base != self.ws.theme.name {
            self.desktop_restore(cx);
        }
        self.desktop_set_input(window, cx);
    }

    /// Call once after the initial theme preference is loaded and after explicit
    /// theme selections or reloads, not on every tick. Reloading the same base
    /// preserves the in-memory preview; selecting a different base restores its
    /// saved overrides if present.
    pub(super) fn desktop_restore(&mut self, cx: &mut Context<Self>) {
        if self.desktop.base == self.ws.theme.name {
            let json = serde_json::Value::Object(self.desktop.overrides.clone()).to_string();
            match theme::load_with_overrides(&self.desktop.base, Some(&json)) {
                Ok(theme) => self.ws.theme = theme,
                Err(error) => self.desktop.status = format!("Cannot restore preview: {error}"),
            }
            cx.notify();
            return;
        }
        self.desktop.base = self.ws.theme.name.clone();
        self.desktop.overrides.clear();
        self.desktop.status.clear();
        let saved = read_user_file(FILE).and_then(|bytes| Saved::decode(&bytes));
        let Some(saved) = saved.filter(|s| s.theme == self.ws.theme.name) else {
            return;
        };
        let json = serde_json::Value::Object(saved.overrides.clone()).to_string();
        match theme::load_with_overrides(&saved.theme, Some(&json)) {
            Ok(theme) => {
                self.ws.theme = theme;
                self.desktop.base = saved.theme;
                self.desktop.overrides = saved.overrides;
                self.desktop.status = "Saved overrides restored.".into();
                cx.notify();
            }
            Err(error) => {
                self.desktop.status = format!("Saved overrides could not be applied: {error}")
            }
        }
    }

    fn desktop_preview(&mut self, cx: &mut Context<Self>) {
        let value = self.desktop.color.read(cx).value().to_string();
        let Some(color) = parse_color(&value) else {
            self.desktop.status = "Enter a color as #RRGGBB.".into();
            cx.notify();
            return;
        };
        let mut overrides = self.desktop.overrides.clone();
        if self.desktop.field == 10 {
            let mut nicks = self.ws.theme.nicks.clone();
            if nicks.is_empty() {
                nicks.push(color);
            } else {
                nicks[0] = color;
            }
            overrides.insert(
                "nicks".into(),
                serde_json::json!(
                    nicks
                        .iter()
                        .map(|n| format!("#{n:06X}"))
                        .collect::<Vec<_>>()
                ),
            );
        } else {
            overrides.insert(
                FIELDS[self.desktop.field].0.into(),
                format!("#{color:06X}").into(),
            );
        }
        match theme::load_with_overrides(
            &self.desktop.base,
            Some(&serde_json::Value::Object(overrides.clone()).to_string()),
        ) {
            Ok(theme) => {
                self.ws.theme = theme;
                self.desktop.overrides = overrides;
                self.desktop.status = "Preview active · save to keep it.".into();
            }
            Err(error) => self.desktop.status = format!("Cannot preview: {error}"),
        }
        cx.notify();
    }

    pub(super) fn desktop_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            Action::Select(index) if index < FIELDS.len() => {
                self.desktop.field = index;
                self.desktop_set_input(window, cx);
            }
            Action::Save => {
                if parse_color(&self.desktop.color.read(cx).value()).is_none() {
                    self.desktop.status = "Enter a valid #RRGGBB color before saving.".into();
                    cx.notify();
                    return;
                }
                let saved = Saved {
                    version: 1,
                    theme: self.desktop.base.clone(),
                    overrides: self.desktop.overrides.clone(),
                };
                let result = (|| -> Result<(), String> {
                    let bytes = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
                    write_user_file(FILE, &bytes)
                })();
                self.desktop.status = match result {
                    Ok(()) => "Saved user overrides for this theme.".into(),
                    Err(error) => format!("Could not save overrides: {error}"),
                };
            }
            Action::Reset => match theme::load(&self.desktop.base) {
                Ok(theme) => {
                    self.ws.theme = theme;
                    self.desktop.overrides.clear();
                    self.desktop.status = "Preview reset. Save to keep the reset.".into();
                    self.desktop_set_input(window, cx);
                }
                Err(error) => self.desktop.status = format!("Cannot reset: {error}"),
            },
            Action::ToggleUnread => {
                self.desktop.widget.unread = !self.desktop.widget.unread;
                self.desktop.drag = None;
                self.desktop_save_widget();
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn desktop_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let button = |id: &'static str, label: &'static str, action: Action| {
            self.tap(id, Choice::Desktop(action), cx)
                .px_3()
                .py_1()
                .bg(rgb(t.raised))
                .border_1()
                .border_color(rgb(t.border))
                .child(label)
        };
        col()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(t.muted))
                    .child(format!(
                        "Editing {} · enter a six-digit hex color to preview",
                        t.name
                    )),
            )
            .child(
                row()
                    .flex_wrap()
                    .children(FIELDS.iter().enumerate().map(|(i, (_, label))| {
                        self.tap(("desktop-field", i), Choice::Desktop(Action::Select(i)), cx)
                            .w(relative(0.5))
                            .gap_2()
                            .px_2()
                            .py_1()
                            .bg(rgb(if i == self.desktop.field {
                                t.raised
                            } else {
                                t.surface
                            }))
                            .child(
                                div()
                                    .size(px(16.))
                                    .bg(rgb(field_color(t, i)))
                                    .border_1()
                                    .border_color(rgb(t.border)),
                            )
                            .child(*label)
                    })),
            )
            .child(
                row()
                    .h(px(36.))
                    .px_2()
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.bg))
                    .child(Input::new(&self.desktop.color).appearance(false)),
            )
            .child(
                row()
                    .gap_2()
                    .child(button("desktop-save", "Save", Action::Save))
                    .child(button("desktop-reset", "Reset preview", Action::Reset))
                    .child(button(
                        "desktop-unread",
                        if self.desktop.widget.unread {
                            "Hide unread widget"
                        } else {
                            "Show unread widget"
                        },
                        Action::ToggleUnread,
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(t.muted))
                    .child(self.desktop.status.clone()),
            )
    }

    fn desktop_save_widget(&mut self) {
        let result = serde_json::to_vec(&self.desktop.widget)
            .map_err(|e| e.to_string())
            .and_then(|bytes| write_user_file(WIDGET_FILE, &bytes));
        if let Err(error) = result {
            self.ws.alert = format!("Could not save desktop widget: {error}");
            self.desktop.status = self.ws.alert.clone();
        }
    }

    /// Forward the root's mouse-move events, even when the pointer leaves the widget.
    pub(super) fn desktop_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dx, dy)) = self.desktop.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.desktop_mouse_up(cx);
            return;
        }
        let viewport = window.viewport_size();
        let (x, y, _, _) = widget_geometry(
            f32::from(event.position.x) - dx,
            f32::from(event.position.y) - dy,
            f32::from(viewport.width),
            f32::from(viewport.height),
        );
        self.desktop.widget.x = x;
        self.desktop.widget.y = y;
        cx.notify();
    }

    /// Forward the root's left mouse-up events; position is persisted once per drag.
    pub(super) fn desktop_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.desktop.drag.take().is_some() {
            self.desktop_save_widget();
            cx.notify();
        }
    }

    /// Mount directly under the relative, window-sized app root, before overlays.
    pub(super) fn desktop_widgets(&self, window: &Window, cx: &Context<Self>) -> Div {
        if !self.desktop.widget.unread {
            return div().absolute().left(px(0.)).top(px(0.)).size(px(0.));
        }
        let viewport = window.viewport_size();
        let (x, y, width, height) = widget_geometry(
            self.desktop.widget.x,
            self.desktop.widget.y,
            f32::from(viewport.width),
            f32::from(viewport.height),
        );
        let unread = self
            .ws
            .links
            .iter()
            .enumerate()
            .fold(0usize, |total, (network, link)| {
                link.session
                    .buffers
                    .iter()
                    .enumerate()
                    .fold(total, |total, (buffer, item)| {
                        if self.ws.hidden.contains(&(network, buffer)) {
                            total
                        } else {
                            total.saturating_add(item.unread)
                        }
                    })
            });
        let t = &self.ws.theme;
        col()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.surface))
            .occlude()
            .child(
                row()
                    .id("desktop-unread-handle")
                    .w_full()
                    .h(px(28.))
                    .flex_none()
                    .px_2()
                    .bg(rgb(t.raised))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, _| {
                            this.desktop.drag =
                                Some((f32::from(e.position.x) - x, f32::from(e.position.y) - y));
                        }),
                    )
                    .child(tag("⠿  UNREAD", t.muted)),
            )
            .child(div().px_2().py_1().text_color(rgb(t.text)).child(format!(
                "{unread} unread message{}",
                if unread == 1 { "" } else { "s" }
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn color_requires_exact_ascii_hex() {
        assert_eq!(parse_color(" #aB012f "), Some(0xab012f));
        for value in ["#abc", "123456", "#12345g", "#１２３", "#1234567", ""] {
            assert_eq!(parse_color(value), None);
        }
    }

    #[test]
    fn saved_data_is_bounded_and_versioned() {
        let saved = Saved {
            version: 1,
            theme: "Vermont".into(),
            overrides: Default::default(),
        };
        assert!(Saved::decode(&serde_json::to_vec(&saved).unwrap()).is_some());
        assert!(Saved::decode(&vec![b' '; MAX_BYTES + 1]).is_none());
        assert!(Saved::decode(br#"{"version":2,"theme":"Vermont","overrides":{}}"#).is_none());
        assert!(
            Saved::decode(br#"{"version":1,"theme":"Vermont","overrides":{},"extra":1}"#).is_none()
        );
    }

    #[test]
    fn widget_settings_are_opt_in_and_bounded() {
        let settings = WidgetSettings::default();
        assert!(!settings.unread);
        assert_eq!(
            WidgetSettings::decode(&serde_json::to_vec(&settings).unwrap()),
            Some(settings)
        );
        assert!(WidgetSettings::decode(br#"{"version":1,"unread":true,"x":-1,"y":2}"#).is_none());
        assert!(WidgetSettings::decode(br#"{"version":2,"unread":true,"x":1,"y":2}"#).is_none());
        assert!(WidgetSettings::decode(&vec![b' '; MAX_BYTES + 1]).is_none());
    }

    #[test]
    fn widget_geometry_fits_and_recovers_after_resize() {
        assert_eq!(
            widget_geometry(900., 800., 400., 300.),
            (220., 228., 180., 72.)
        );
        assert_eq!(widget_geometry(900., 800., 100., 40.), (0., 0., 100., 40.));
        assert_eq!(widget_geometry(-20., -5., 800., 600.), (0., 0., 180., 72.));
    }
}
