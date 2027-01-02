use super::*;
use crate::workspace::{KEY_LABELS, PAGE_SIZE};

pub(super) fn whois_target(input: &str) -> Option<&str> {
    let (command, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    command.eq_ignore_ascii_case("/whois").then(|| rest.trim())
}

impl Iarsee {
    pub(super) fn bound_key(&self, key: &str) -> Option<Choice> {
        let slot = key
            .strip_prefix('f')?
            .parse::<usize>()
            .ok()?
            .checked_sub(2)?;
        Some(match self.ws.bindings.get(slot)? {
            1 => Choice::NextUnread,
            2 => Choice::Open(Overlay::Unread),
            3 => Choice::Open(Overlay::Directory),
            4 => Choice::Open(Overlay::Friends),
            5 => Choice::Open(Overlay::Studio),
            6 => Choice::Open(Overlay::Links),
            7 => Choice::Open(Overlay::Catalog),
            8 => Choice::Open(Overlay::Desktop),
            9 => Choice::Open(Overlay::Peers),
            10 => Choice::PopChat,
            11 => Choice::Run("/history".into()),
            12 => Choice::Run("/mentions".into()),
            13 => Choice::Open(Overlay::Avatars),
            14 => Choice::Open(Overlay::Appearance),
            15 => Choice::Open(Overlay::AppStudio),
            16 => Choice::Open(Overlay::Workspaces),
            17 => Choice::Open(Overlay::Pixels),
            _ => return None,
        })
    }

    pub(super) fn shortcuts_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        col()
            .gap_1()
            .children(self.ws.bindings.iter().enumerate().map(|(i, &binding)| {
                let button = |forward| {
                    self.tap(
                        (if forward { "key-next" } else { "key-prev" }, i),
                        Choice::Bind(i, forward),
                        cx,
                    )
                    .size(px(30.))
                    .justify_center()
                    .bg(rgb(t.raised))
                    .child(if forward { ">" } else { "<" })
                };
                row()
                    .gap_2()
                    .py_1()
                    .px_2()
                    .bg(rgb(t.bg))
                    .child(
                        self.display(format!("F{}", i + 2), t.accent, 14.)
                            .w(px(48.)),
                    )
                    .child(div().flex_1().child(KEY_LABELS[binding as usize]))
                    .child(button(false))
                    .child(button(true))
            }))
            .child(self.panel_note("Saved locally. F1 opens About and F10 opens the menu."))
    }

    pub(super) fn unread_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let keys = self.ws.unread();
        if keys.is_empty() {
            return col().py_3().child(self.panel_note("All caught up."));
        }
        col()
            .gap_1()
            .children(keys.into_iter().enumerate().map(|(i, key)| {
                let b = self.ws.buffer(key);
                self.tap(("unread-row", i), Choice::Switch(key), cx)
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(rgb(t.bg))
                    .child(tag(b.name.clone(), t.accent))
                    .child(
                        self.panel_note(self.ws.links[key.0].session.name.clone())
                            .flex_1()
                            .truncate(),
                    )
                    .child(tag(format!("{} unread", b.unread), t.text))
                    .when(b.mentions > 0, |r| {
                        r.child(tag(format!("{} mentions", b.mentions), t.warning))
                    })
            }))
    }

    pub(super) fn result_range(&self, count: usize) -> std::ops::Range<usize> {
        let end = count.saturating_sub(self.ws.result_page() * PAGE_SIZE);
        end.saturating_sub(PAGE_SIZE)..end
    }

    pub(super) fn search_footer(&self, count: usize, cx: &Context<Self>) -> Div {
        let page = self.result_range(count);
        let label = if count == 0 {
            "0 results".into()
        } else {
            format!("{}–{} of {}", page.start + 1, page.end, count)
        };
        row()
            .gap_2()
            .child(self.panel_note(label))
            .when(page.start > 0, |r| {
                r.child(self.panel_action("Older", Choice::Page(true), false, cx))
            })
            .when(page.end < count, |r| {
                r.child(self.panel_action("Newer", Choice::Page(false), false, cx))
            })
            .child(self.panel_action("Refine", Choice::RefineSearch, true, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::whois_target;

    #[test]
    fn whois_only_matches_an_exact_command() {
        assert_eq!(whois_target("/WHOIS    Fern"), Some("Fern"));
        assert_eq!(whois_target("/whois"), Some(""));
        assert_eq!(whois_target("/whoisall Fern"), None);
        assert_eq!(whois_target("say /whois Fern"), None);
    }
}
