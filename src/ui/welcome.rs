//! Keep the first-run choices and keyboard actions in the same order.
//! Returning users can reach protected storage without a startup vault probe.
use super::*;

gpui_kit::actions!(iarsee, [WelcomeNext, WelcomePrevious]);

const CONTEXT: &str = "IarseeWelcome";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", WelcomeNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", WelcomePrevious, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    Host,
    Join,
    Irc,
    Lab,
    Devices,
    Studio,
    Workspaces,
    Pixels,
    Return,
    Review,
}

// Rooms exposes only a content-free shell label. A disconnected room may
// have ended normally or lost its connection; retry is decided inside Rooms.
fn options(status: Option<&str>) -> &'static [Start] {
    use Start::*;
    match status {
        None => &[Host, Join, Irc, Lab, Studio, Workspaces, Pixels, Devices],
        Some("Disconnected" | "Unread · Disconnected") => {
            &[Review, Irc, Lab, Studio, Workspaces, Pixels]
        }
        Some(_) => &[Return, Irc, Lab, Studio, Workspaces, Pixels],
    }
}

impl Start {
    fn action(self) -> Choice {
        match self {
            Self::Host => Choice::Room(rooms::Action::Create),
            Self::Join => Choice::Room(rooms::Action::Join),
            Self::Irc => Choice::Open(Overlay::Connect),
            Self::Lab => Choice::Run("/demo".into()),
            Self::Studio => Choice::Open(Overlay::AppStudio),
            Self::Workspaces => Choice::Open(Overlay::Workspaces),
            Self::Pixels => Choice::Open(Overlay::Pixels),
            Self::Devices | Self::Return | Self::Review => Choice::Room(rooms::Action::Home),
        }
    }

    fn description(self) -> (&'static str, &'static str) {
        match self {
            Self::Host => (
                "Create room",
                "Ask for the other device’s card, then create a private invitation.",
            ),
            Self::Join => (
                "Join room",
                "Share your device card with the host, then review their invitation.",
            ),
            Self::Irc => (
                "Connect to IRC",
                "Choose a server and nickname for a separate IRC session.",
            ),
            Self::Lab => (
                "Explore the Lab",
                "Try chat and apps offline with sample conversations.",
            ),
            Self::Studio => (
                "App Studio",
                "Build a poll and test it with simulated participants.",
            ),
            Self::Workspaces => (
                "Workspace Manager",
                "Customize a starting layout and review shared templates.",
            ),
            Self::Pixels => ("Sprite Editor", "Draw on a local 16 × 16 canvas."),
            Self::Return => (
                "Return to room",
                "Read chat or manage app sharing. Leave this room before starting another.",
            ),
            Self::Review => (
                "Review disconnected room",
                "Check for reconnect options. Review the chat and draft before discarding them.",
            ),
            Self::Devices => (
                "Device & saved messages",
                "Save or restore this device, review local copies or open the protected outbox.",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Navigation {
    Next,
    Previous,
    First,
    Last,
    Open,
}

impl Navigation {
    fn from_key(key: &str, shift: bool) -> Option<Self> {
        match (key, shift) {
            ("tab" | "down", false) => Some(Self::Next),
            ("tab", true) | ("up", false) => Some(Self::Previous),
            ("home", false) => Some(Self::First),
            ("end", false) => Some(Self::Last),
            ("enter" | "space", false) => Some(Self::Open),
            _ => None,
        }
    }

    fn index(self, choice: usize, count: usize) -> usize {
        let current = choice % count;
        match self {
            Self::Next => (current + 1) % count,
            Self::Previous => (current + count - 1) % count,
            Self::First => 0,
            Self::Last => count - 1,
            Self::Open => current,
        }
    }
}

impl Iarsee {
    fn navigate_welcome(
        &mut self,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay != Some(Overlay::Welcome)
            || self.ws.results.is_some()
            || self.menu.is_some()
        {
            return false;
        }
        let entries = options(self.hidden_room_status());
        self.choice = navigation.index(self.choice, entries.len());
        if navigation == Navigation::Open {
            self.act(entries[self.choice].action(), window, cx);
        } else {
            let scroll = &self.dialog_scroll;
            let fraction = self.choice as f32 / (entries.len() - 1) as f32;
            scroll.set_offset(point(px(0.), -scroll.max_offset().y * fraction));
            cx.notify();
        }
        true
    }

    pub(super) fn welcome_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if key.modifiers.control || key.modifiers.platform || key.modifiers.alt {
            return false;
        }
        let Some(nav) = Navigation::from_key(&key.key, key.modifiers.shift) else {
            return false;
        };
        self.navigate_welcome(nav, window, cx)
    }

    pub(super) fn welcome_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let status = self.hidden_room_status();
        let entries = options(status);
        let selected_index = self.choice % entries.len();
        col()
            // The shell tracks its own panel focus on an ancestor. Bind Tab
            // here on the focused Welcome node before GPUI's root traversal.
            .track_focus(&self.welcome_focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &WelcomeNext, w, cx| {
                this.navigate_welcome(Navigation::Next, w, cx);
            }))
            .on_action(cx.listener(|this, _: &WelcomePrevious, w, cx| {
                this.navigate_welcome(Navigation::Previous, w, cx);
            }))
            .gap_2()
            .child(match status {
                Some(label) => tag(format!("Private room · {label}"), t.secondary),
                None => tag(
                    "Private rooms connect two devices on the same local network.",
                    t.secondary,
                ),
            })
            .children(entries.iter().copied().enumerate().map(|(i, entry)| {
                let (title, hint) = entry.description();
                let selected = i == selected_index;
                self.tap(("welcome-option", i), entry.action(), cx)
                    .flex_none()
                    .p_2()
                    .gap_3()
                    .border_1()
                    .border_color(rgb(if selected { t.accent } else { t.border }))
                    .bg(rgb(t.bg))
                    .child(self.display(format!("{:02}", i + 1), t.accent, 16.))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .child(tag(title, if selected { t.accent } else { t.text }))
                            .child(self.panel_note(hint)),
                    )
                    .child(self.icon(Glyph::ChevronRight, 13., t.secondary))
            }))
            .child(self.panel_note(
                "Tab / Shift+Tab or ↑ / ↓ to choose · Enter or Space to open · /start to return",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Navigation, Overlay, Start, options, rooms};

    #[test]
    fn onboarding_keeps_irc_and_lab_positions_and_wraps_to_manual_recovery() {
        let entries = options(None);
        let last = Navigation::Previous.index(0, entries.len());
        assert_eq!(entries[last], Start::Devices);
        assert!(matches!(
            entries[last].action(),
            Choice::Room(rooms::Action::Home)
        ));
        assert_eq!(Navigation::Next.index(last, entries.len()), 0);
        assert!(matches!(
            entries[0].action(),
            Choice::Room(rooms::Action::Create)
        ));
        assert!(matches!(
            entries[1].action(),
            Choice::Room(rooms::Action::Join)
        ));
        assert!(matches!(
            entries[2].action(),
            Choice::Open(Overlay::Connect)
        ));
        assert!(matches!(entries[3].action(), Choice::Run(cmd) if cmd == "/demo"));
    }

    #[test]
    fn retained_room_replaces_setup_and_opens_without_leaving_or_reconnecting() {
        for (status, first) in [
            ("Connected · Chat only", Start::Return),
            ("Connected · App sharing pending", Start::Return),
            ("Connected · Sharing apps", Start::Return),
            ("Disconnected", Start::Review),
        ] {
            let entries = options(Some(status));
            assert_eq!(
                entries,
                &[
                    first,
                    Start::Irc,
                    Start::Lab,
                    Start::Studio,
                    Start::Workspaces,
                    Start::Pixels
                ]
            );
            assert_eq!(options(Some(&format!("Unread · {status}"))), entries);
            assert!(matches!(first.action(), Choice::Room(rooms::Action::Home)));
        }
        assert_ne!(Start::Return.description(), Start::Review.description());
    }

    #[test]
    fn keyboard_wraps_over_visible_rows_and_opens_only_on_activation() {
        use Navigation::*;
        for status in [
            None,
            Some("Unread · Connected · Chat only"),
            Some("Disconnected"),
        ] {
            let count = options(status).len();
            let index = |key, shift, current| {
                Navigation::from_key(key, shift)
                    .unwrap()
                    .index(current, count)
            };
            assert_eq!(index("tab", true, 0), count - 1);
            assert_eq!(index("tab", false, count - 1), 0);
            assert_eq!(index("end", false, 0), count - 1);
            assert_eq!(index("home", false, count - 1), 0);
            for i in 0..count {
                assert_eq!(index("up", false, i), Previous.index(i, count));
                assert_eq!(index("down", false, i), Next.index(i, count));
                assert_eq!(Open.index(i, count), i);
            }
        }
        for key in ["enter", "space"] {
            assert_eq!(Navigation::from_key(key, false), Some(Open));
            assert_eq!(Navigation::from_key(key, true), None);
        }
        assert_eq!(Navigation::from_key("escape", false), None);
    }
}
