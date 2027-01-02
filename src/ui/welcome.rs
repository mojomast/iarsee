//! Keep the first-run choices and keyboard actions in the same order.
//! Returning users can reach protected storage without a startup vault probe.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Host,
    Join,
    Irc,
    Lab,
    Rooms,
}

const OPTIONS: [Start; 5] = [
    Start::Host,
    Start::Join,
    Start::Irc,
    Start::Lab,
    Start::Rooms,
];

impl Start {
    fn action(self) -> Choice {
        match self {
            Self::Host => Choice::Room(rooms::Action::Create),
            Self::Join => Choice::Room(rooms::Action::Join),
            Self::Irc => Choice::Open(Overlay::Connect),
            Self::Lab => Choice::Run("/demo".into()),
            Self::Rooms => Choice::Room(rooms::Action::Home),
        }
    }

    fn description(self, returning: bool) -> (&'static str, &'static str) {
        match self {
            Self::Host => (
                "Create room",
                "Invite one person on your LAN. Ask for their device card first.",
            ),
            Self::Join => (
                "Join room",
                "Share your device card, then check the host’s invitation.",
            ),
            Self::Irc => (
                "Connect to IRC",
                "Choose a server and nickname for a separate IRC session.",
            ),
            Self::Lab => (
                "Explore the Lab",
                "Try chat and apps offline with sample conversations.",
            ),
            Self::Rooms if returning => (
                "Return to room",
                "Review the current conversation or manage sharing.",
            ),
            Self::Rooms => (
                "Device & saved messages",
                "Save or restore your device before pairing, or review your protected outbox.",
            ),
        }
    }
}

fn step(index: usize, reverse: bool) -> usize {
    let count = OPTIONS.len();
    (index % count + if reverse { count - 1 } else { 1 }) % count
}

impl Iarsee {
    pub(super) fn move_welcome_selection(&mut self, reverse: bool) {
        self.choice = step(self.choice, reverse);
        let scroll = &self.dialog_scroll;
        let fraction = self.choice as f32 / (OPTIONS.len() - 1) as f32;
        scroll.set_offset(point(px(0.), -scroll.max_offset().y * fraction));
    }

    pub(super) fn welcome_action(&self) -> Choice {
        OPTIONS[self.choice % OPTIONS.len()].action()
    }

    pub(super) fn welcome_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let returning = self.hidden_room_status().is_some();
        col()
            .gap_2()
            .child(self.panel_note("Your conversations. Your applications. Your rules."))
            .child(tag(
                "Private LAN rooms · No account or internet required",
                t.secondary,
            ))
            .children(OPTIONS.into_iter().enumerate().map(|(i, entry)| {
                let (title, hint) = entry.description(returning);
                let selected = i == self.choice;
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
            .child(self.panel_note("Use ↑ or ↓ to choose, then Enter. Type /start to return here."))
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, OPTIONS, Overlay, Start, rooms, step};

    #[test]
    fn onboarding_keeps_irc_and_lab_positions_and_wraps_to_manual_recovery() {
        let last = step(0, true);
        assert!(matches!(
            OPTIONS[last].action(),
            Choice::Room(rooms::Action::Home)
        ));
        assert_eq!(step(last, false), 0);
        assert!(matches!(
            OPTIONS[0].action(),
            Choice::Room(rooms::Action::Create)
        ));
        assert!(matches!(
            OPTIONS[1].action(),
            Choice::Room(rooms::Action::Join)
        ));
        assert!(matches!(
            OPTIONS[2].action(),
            Choice::Open(Overlay::Connect)
        ));
        assert!(matches!(OPTIONS[3].action(), Choice::Run(cmd) if cmd == "/demo"));
        assert_ne!(
            Start::Rooms.description(true),
            Start::Rooms.description(false)
        );
    }
}
