use super::*;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

#[derive(Clone)]
pub(super) struct NickTarget {
    key: Key,
    network: String,
    endpoint: String,
    buffer: String,
    nick: String,
    channel: bool,
    popup: Vec<String>,
}

fn valid_nick(nick: &str) -> bool {
    !nick.is_empty()
        && nick.len() <= 128
        && !nick.starts_with(['$', ':', '#', '&', '+', '!', '@', '%', '~', '/'])
        && !nick.chars().any(|c| {
            c.is_whitespace()
                || crate::plugins::unsafe_display_char(c)
                || matches!(c, ',' | '*' | '?' | '!' | '@' | '.')
        })
}

fn valid_channel(channel: &str) -> bool {
    channel.len() > 1
        && channel.len() <= 200
        && channel.starts_with(['#', '&', '+', '!'])
        && !channel
            .chars()
            .any(|c| c.is_whitespace() || crate::plugins::unsafe_display_char(c) || c == ',')
}

impl Iarsee {
    pub(super) fn nick_target(&self, key: Key, nick: &str) -> Option<NickTarget> {
        if !valid_nick(nick) {
            return None;
        }
        let link = self.ws.links.get(key.0)?;
        let prefixes = link
            .session
            .support
            .get("PREFIX")
            .and_then(|value| value.split_once(')').map(|(_, prefixes)| prefixes))
            .unwrap_or("@+");
        let channel_types = link
            .session
            .support
            .get("CHANTYPES")
            .map_or("#&", String::as_str);
        if nick.starts_with(|c| prefixes.contains(c) || channel_types.contains(c)) {
            return None;
        }
        let buffer = &link.session.buffers.get(key.1)?.name;
        Some(NickTarget {
            key,
            network: link.session.name.clone(),
            endpoint: link.endpoint.clone(),
            buffer: buffer.clone(),
            nick: nick.to_owned(),
            channel: link.session.channel_target(buffer) == Some(buffer.as_str())
                && valid_channel(buffer),
            popup: ["message", "mention", "copy", "whois", "kick", "voice", "op"]
                .into_iter()
                .filter(|name| self.ws.automation.popup_enabled(name))
                .map(str::to_owned)
                .collect(),
        })
    }

    pub(super) fn message_nick(
        &mut self,
        target: &NickTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.nick_action(target, NickAction::Message, window, cx);
    }

    fn nick_action(
        &mut self,
        target: &NickTarget,
        action: NickAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.ws.active == target.key
            && self
                .nick_target(target.key, &target.nick)
                .is_some_and(|current| {
                    current.network == target.network
                        && current.endpoint == target.endpoint
                        && current.buffer == target.buffer
                        && current.channel == target.channel
                });
        if !same {
            self.ws.alert = "Conversation changed. Open the nickname menu again.".into();
            cx.notify();
            return;
        }
        match action {
            NickAction::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(target.nick.clone()))
            }
            NickAction::Message => {
                let old = self.ws.active;
                let index = self.ws.links[old.0].session.ensure(&target.nick);
                self.ws.select((old.0, index));
                self.switched(old, window, cx);
            }
            NickAction::Whois => {
                if let Err(error) = self.ws.whois(&target.nick) {
                    self.ws.alert = error;
                }
            }
            NickAction::Mention => {
                let draft = self.composer.read(cx).value().to_string();
                if draft.trim_start().starts_with('/') {
                    self.ws.alert = "Finish your command before inserting a mention.".into();
                    cx.notify();
                    return;
                }
                // Do not turn an empty composer into an executable slash command.
                let separator = if draft.is_empty() || draft.ends_with(char::is_whitespace) {
                    ""
                } else {
                    " "
                };
                let text = format!("{draft}{separator}{} ", target.nick);
                self.composer.update(cx, |s, cx| {
                    s.set_value(text, window, cx);
                    s.focus(window, cx);
                });
            }
            NickAction::Moderate(command) => {
                if !target.channel {
                    self.ws.alert = "Select the original channel first.".into();
                } else if !self.composer.read(cx).value().is_empty() {
                    self.ws.alert =
                        "Finish your current draft before preparing a moderation command.".into();
                } else if self.ws.aliases.contains_key(command) {
                    self.ws.alert =
                        format!("/{command} is an alias; remove it before preparing this command.");
                } else {
                    let text = format!("/{command} {} {}", target.buffer, target.nick);
                    self.composer.update(cx, |s, cx| {
                        s.set_value(text, window, cx);
                        s.focus(window, cx);
                    });
                }
            }
        }
        cx.notify();
    }
}

#[derive(Clone, Copy)]
enum NickAction {
    Message,
    Mention,
    Copy,
    Whois,
    Moderate(&'static str),
}

pub(super) fn menu(
    mut menu: PopupMenu,
    owner: WeakEntity<Iarsee>,
    target: Option<NickTarget>,
) -> PopupMenu {
    let Some(target) = target else {
        return menu;
    };
    menu = menu.label(target.nick.clone());
    for (name, label, action) in [
        ("message", "Message", NickAction::Message),
        ("mention", "Mention", NickAction::Mention),
        ("copy", "Copy nickname", NickAction::Copy),
        ("whois", "WHOIS", NickAction::Whois),
    ] {
        if !target.popup.iter().any(|item| item == name) {
            continue;
        }
        let owner = owner.clone();
        let target = target.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| this.nick_action(&target, action, window, cx));
        }));
    }
    if target.channel {
        menu = menu.separator();
        for (label, command) in [
            ("Prepare kick…", "kick"),
            ("Prepare voice…", "voice"),
            ("Prepare op…", "op"),
        ] {
            if !target.popup.iter().any(|item| item == command) {
                continue;
            }
            let owner = owner.clone();
            let target = target.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.nick_action(&target, NickAction::Moderate(command), window, cx)
                });
            }));
        }
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::{valid_channel, valid_nick};
    #[test]
    fn nickname_boundaries() {
        for nick in ["alice", "bob_42", "[test]", "élise"] {
            assert!(valid_nick(nick), "{nick}");
        }
        for nick in [
            "",
            "@alice",
            "+alice",
            "~alice",
            "&alice",
            "%alice",
            "/quit",
            "a,b",
            "a\nb",
            "server.example",
            "a!b",
        ] {
            assert!(!valid_nick(nick), "{nick}");
        }
    }
    #[test]
    fn channel_boundaries() {
        for channel in ["#room", "&local"] {
            assert!(valid_channel(channel));
        }
        for channel in ["#", "room", "#a,b", "#a\nb", "#a b"] {
            assert!(!valid_channel(channel));
        }
    }
}
