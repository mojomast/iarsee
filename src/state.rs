use chrono::{DateTime, Local};

use crate::model::{Buffer, Kind, Line, NetEvent, Session, Wire};

const STATUS: usize = 0;
const HISTORY_BATCH: &str = "\0history:";
const MAX_HISTORY_BATCHES: usize = 32;
const NAMES_REPLY: &str = "\0names:";

impl Session {
    pub fn new(name: &str, nick: &str) -> Self {
        Self {
            name: name.into(),
            nick: nick.into(),
            buffers: vec![Buffer {
                name: "Status".into(),
                ..Buffer::default()
            }],
            ..Self::default()
        }
    }

    pub fn ensure(&mut self, name: &str) -> usize {
        if self.buffers.is_empty() {
            self.buffers.push(Buffer {
                name: "Status".into(),
                ..Buffer::default()
            });
        }
        if let Some(index) = self.find(name) {
            return index;
        }
        let index = self.buffers.len();
        self.buffers.push(Buffer {
            name: name.into(),
            ..Buffer::default()
        });
        index
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let mapping = self.mapping();
        self.buffers
            .iter()
            .position(|buffer| same(&buffer.name, name, mapping))
    }

    pub fn push(&mut self, index: usize, line: Line, active: Option<usize>) {
        if self.buffers.is_empty() && index == STATUS {
            self.ensure("Status");
        }
        if let Some(buffer) = self.buffers.get_mut(index) {
            if active != Some(index) {
                buffer.unread += 1;
                buffer.mentions += usize::from(line.highlight);
            }
            buffer.lines.push(line);
        }
    }

    pub fn live_chat(&self, wire: &Wire) -> bool {
        matches!(wire.command.as_str(), "PRIVMSG" | "NOTICE")
            && !wire.prefix.is_empty()
            && !wire.tags.contains_key("batch")
            && !same(source(&wire.prefix), &self.nick, self.mapping())
    }

    pub fn receive_highlights(
        &mut self,
        event: NetEvent,
        active: Option<usize>,
        highlights: &[String],
    ) -> Vec<(usize, Line)> {
        let eligible = matches!(&event, NetEvent::Message(wire) if self.live_chat(wire));
        let (mut lines, count_unread) = match event {
            NetEvent::Status(text) => {
                (vec![(STATUS, make_line(None, "", text, Kind::Event))], true)
            }
            NetEvent::Online(nick) => {
                self.nick = nick;
                self.online = true;
                (Vec::new(), false)
            }
            NetEvent::Offline => {
                self.online = false;
                self.support.clear();
                for buffer in &mut self.buffers {
                    buffer.users.clear();
                }
                (
                    vec![(
                        STATUS,
                        make_line(None, "", "Disconnected".into(), Kind::Event),
                    )],
                    true,
                )
            }
            NetEvent::Message(wire) => {
                let from_self = !wire.prefix.is_empty()
                    && same(source(&wire.prefix), &self.nick, self.mapping());
                if wire.command == "BATCH" {
                    self.history_batch(&wire);
                    (Vec::new(), false)
                } else if wire.tags.contains_key("batch") {
                    let history = self.history_target(&wire);
                    let mut lines =
                        if history.is_some_and(|target| self.history_chat(&wire, target)) {
                            self.chat(&wire, false)
                        } else {
                            Vec::new()
                        };
                    for (_, line) in &mut lines {
                        line.highlight = false;
                    }
                    (lines, false)
                } else {
                    (self.message(&wire), !from_self)
                }
            }
        };
        if eligible && !highlights.is_empty() {
            for (index, line) in &mut lines {
                if *index != STATUS && matches!(line.kind, Kind::Chat | Kind::Action | Kind::Notice)
                {
                    let text = line.text.to_lowercase();
                    line.highlight |= highlights
                        .iter()
                        .any(|word| text.contains(&word.to_lowercase()));
                }
            }
        }
        self.append(lines, active, count_unread)
    }

    pub fn echo(&mut self, wire: Wire, active: Option<usize>) -> Vec<(usize, Line)> {
        let lines = self.chat(&wire, true);
        self.append(lines, active, false)
    }

    fn append(
        &mut self,
        lines: Vec<(usize, Line)>,
        active: Option<usize>,
        count_unread: bool,
    ) -> Vec<(usize, Line)> {
        for (index, line) in &lines {
            self.push(
                *index,
                line.clone(),
                if count_unread { active } else { Some(*index) },
            );
        }
        lines
    }

    fn mapping(&self) -> &str {
        self.support
            .get("CASEMAPPING")
            .map_or("rfc1459", String::as_str)
    }

    pub(crate) fn casefold(&self, name: &str) -> String {
        name.chars().map(|ch| fold(ch, self.mapping())).collect()
    }

    pub(crate) fn same_name(&self, a: &str, b: &str) -> bool {
        same(a, b, self.mapping())
    }

    pub(crate) fn member_nick<'a>(&self, user: &'a str) -> &'a str {
        user_parts(user, self.prefixes().1).1
    }

    pub fn is_own_join(&self, msg: &Wire) -> bool {
        msg.command == "JOIN"
            && !msg.tags.contains_key("batch")
            && same(source(&msg.prefix), &self.nick, self.mapping())
    }

    pub fn departed_channel(&self, msg: &Wire) -> Option<usize> {
        if msg.tags.contains_key("batch") {
            return None;
        }
        let nick = match msg.command.as_str() {
            "PART" => source(&msg.prefix),
            "KICK" => msg.params.get(1)?.as_str(),
            _ => return None,
        };
        if !same(nick, &self.nick, self.mapping()) {
            return None;
        }
        self.find(msg.params.first()?)
    }

    /// Never infer a grant from the rendered buffer: history and status-target
    /// messages can also be routed into a normal channel timeline.
    pub fn app_chat(&self, msg: &Wire) -> bool {
        msg.command == "PRIVMSG" && msg.params.len() == 2 && self.app_target(msg).is_some()
    }

    fn app_target<'a>(&self, msg: &'a Wire) -> Option<&'a str> {
        let target = msg.params.first()?.as_str();
        (!msg.tags.contains_key("batch")
            && target.starts_with(['#', '&'])
            && !target.contains(',')
            && self.channel_target(target) == Some(target))
        .then_some(target)
    }

    /// Classify state changes before rendering. No prefix, reason, account,
    /// affected user, topic text or server tags cross this interface.
    pub fn app_activity(&self, msg: &Wire) -> Option<(usize, &'static str)> {
        if !self.online || msg.prefix.is_empty() {
            return None;
        }
        let kind = match msg.command.as_str() {
            "JOIN" => "join",
            "PART" => "part",
            "TOPIC" if msg.params.len() == 2 => "topic",
            "KICK"
                if msg
                    .params
                    .get(1)
                    .is_some_and(|nick| !nick.is_empty() && !nick.contains(',')) =>
            {
                "kick"
            }
            _ => return None,
        };
        let index = self.find(self.app_target(msg)?)?;
        Some((index, kind))
    }

    pub fn channel_target<'a>(&self, target: &'a str) -> Option<&'a str> {
        let types = self.support.get("CHANTYPES").map_or("#&", String::as_str);
        let prefixes = self.support.get("STATUSMSG").map_or("", String::as_str);
        if target.starts_with(|c| types.contains(c)) {
            return Some(target);
        }
        let target = target.trim_start_matches(|c| prefixes.contains(c));
        target.starts_with(|c| types.contains(c)).then_some(target)
    }

    fn prefixes(&self) -> (&str, &str) {
        match self.support.get("PREFIX").map(String::as_str) {
            Some("") => ("", ""),
            Some(value) => value
                .strip_prefix('(')
                .and_then(|value| value.split_once(')'))
                .unwrap_or(("ov", "@+")),
            None => ("ov", "@+"),
        }
    }

    fn history_target(&self, wire: &Wire) -> Option<&str> {
        wire.tags
            .get("batch")
            .and_then(|id| self.support.get(&format!("{HISTORY_BATCH}{id}")))
            .and_then(|batch| batch.split_once('\0'))
            .map(|(_, target)| target)
    }

    fn history_batch(&mut self, wire: &Wire) {
        let Some(marker) = wire.params.first() else {
            return;
        };
        let id = marker.get(1..).unwrap_or_default();
        if id.is_empty() || id.len() > 80 || id.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return;
        }
        let key = format!("{HISTORY_BATCH}{id}");
        if marker.starts_with('-') {
            let mut closed = vec![id.to_owned()];
            while let Some(parent) = closed.pop() {
                self.support.remove(&format!("{HISTORY_BATCH}{parent}"));
                closed.extend(self.support.iter().filter_map(|(key, value)| {
                    let child = key.strip_prefix(HISTORY_BATCH)?;
                    let (owner, _) = value.split_once('\0')?;
                    (owner == parent).then(|| child.to_owned())
                }));
            }
            return;
        }
        if !marker.starts_with('+')
            || self.support.contains_key(&key)
            || self
                .support
                .keys()
                .filter(|key| key.starts_with(HISTORY_BATCH))
                .count()
                >= MAX_HISTORY_BATCHES
        {
            return;
        }
        let parent = wire.tags.get("batch").map_or("", String::as_str);
        let target = if !parent.is_empty() {
            let Some(target) = self.history_target(wire) else {
                return;
            };
            target
        } else {
            let kind = wire.params.get(1).map_or("", String::as_str);
            let target = wire.params.get(2).map_or("", String::as_str);
            match kind {
                "chathistory" | "draft/chathistory" if !target.is_empty() => target,
                "znc.in/playback" if target == "*" => "",
                "znc.in/playback" => target,
                _ => return,
            }
        };
        if !target.contains([',', '\0']) && !target.chars().any(char::is_whitespace) {
            self.support.insert(key, format!("{parent}\0{target}"));
        }
    }

    fn history_chat(&self, wire: &Wire, destination: &str) -> bool {
        if !matches!(wire.command.as_str(), "PRIVMSG" | "NOTICE") || wire.prefix.is_empty() {
            return false;
        }
        let Some(target) = wire
            .params
            .first()
            .filter(|target| !target.is_empty() && !target.contains(','))
        else {
            return false;
        };
        let sender = source(&wire.prefix);
        let conversation = if let Some(channel) = self.channel_target(target) {
            channel
        } else if self.same_name(sender, &self.nick) {
            target
        } else if self.same_name(target, &self.nick) {
            sender
        } else {
            return false;
        };
        destination.is_empty() || self.same_name(destination, conversation)
    }

    fn chat(&mut self, wire: &Wire, outgoing: bool) -> Vec<(usize, Line)> {
        let mut kind = if wire.command.eq_ignore_ascii_case("NOTICE") {
            Kind::Notice
        } else if wire.command.eq_ignore_ascii_case("PRIVMSG") {
            Kind::Chat
        } else {
            return Vec::new();
        };
        let [targets, text, ..] = wire.params.as_slice() else {
            return Vec::new();
        };
        let mut text = text.as_str();
        if kind == Kind::Chat
            && let Some(action) = text
                .strip_prefix('\x01')
                .and_then(|rest| rest.strip_suffix('\x01'))
                .and_then(|rest| {
                    if rest == "ACTION" {
                        Some("")
                    } else {
                        rest.strip_prefix("ACTION ")
                    }
                })
        {
            kind = Kind::Action;
            text = action;
        }
        let nick = if outgoing {
            self.nick.clone()
        } else {
            source(&wire.prefix).to_owned()
        };
        let from_self = same(&nick, &self.nick, self.mapping());
        let user_source = !nick.is_empty()
            && (wire.prefix.contains(['!', '@'])
                || (!nick.contains('.') && !nick.eq_ignore_ascii_case("localhost")));
        let mut lines = Vec::new();
        for target in targets.split(',').filter(|target| !target.is_empty()) {
            let index = if let Some(channel) = self.channel_target(target) {
                self.ensure(channel)
            } else if outgoing || from_self {
                self.ensure(target)
            } else if user_source && same(target, &self.nick, self.mapping()) {
                self.ensure(&nick)
            } else {
                STATUS
            };
            if lines.iter().any(|(existing, _)| *existing == index) {
                continue;
            }
            let mut line = make_line(Some(wire), &nick, text.into(), kind);
            line.highlight = !outgoing
                && !from_self
                && (index != STATUS || user_source)
                && mentions(text, &self.nick, self.mapping());
            lines.push((index, line));
        }
        lines
    }

    fn message(&mut self, wire: &Wire) -> Vec<(usize, Line)> {
        let command = wire.command.to_ascii_uppercase();
        let nick = source(&wire.prefix);
        let params = &wire.params;
        let first = params.first().map_or("", String::as_str);
        let second = params.get(1).map_or("", String::as_str);
        let own = !nick.is_empty() && same(nick, &self.nick, self.mapping());
        let event = |index, text| (index, make_line(Some(wire), nick, text, Kind::Event));
        match command.as_str() {
            "PRIVMSG" | "NOTICE" => self.chat(wire, false),
            "001" => {
                if !first.is_empty() {
                    self.nick = first.into();
                }
                vec![event(STATUS, params.get(1..).unwrap_or_default().join(" "))]
            }
            "005" => {
                for token in params
                    .iter()
                    .skip(1)
                    .filter(|token| !token.is_empty() && !token.contains(char::is_whitespace))
                {
                    if let Some(key) = token.strip_prefix('-') {
                        self.support.remove(&key.to_ascii_uppercase());
                    } else {
                        let (key, value) = token.split_once('=').unwrap_or((token, ""));
                        self.support.insert(key.to_ascii_uppercase(), value.into());
                    }
                }
                Vec::new()
            }
            "353" | "366" => {
                self.names(command.as_str(), params);
                Vec::new()
            }
            "JOIN" if !first.is_empty() => {
                let index = self.ensure(first);
                if own {
                    self.buffers[index].users.clear();
                    self.buffers[index].topic.clear();
                    self.support.remove(&format!("{NAMES_REPLY}{index}"));
                }
                self.upsert_user(index, nick);
                vec![event(index, format!("{nick} joined {first}"))]
            }
            "PART" | "KICK" if !first.is_empty() => {
                let is_kick = command == "KICK";
                let target = if is_kick { second } else { nick };
                let reason = params.get(if is_kick { 2 } else { 1 }).map(String::as_str);
                let Some(index) = self.find(first) else {
                    return Vec::new();
                };
                if same(target, &self.nick, self.mapping()) {
                    self.buffers[index].users.clear();
                    self.support.remove(&format!("{NAMES_REPLY}{index}"));
                } else {
                    self.remove_user(index, target);
                }
                let text = if is_kick {
                    format!("{nick} kicked {target} from {first}")
                } else {
                    format!("{nick} left {first}")
                };
                vec![event(index, with_reason(text, reason))]
            }
            "QUIT" | "NICK" => {
                let rename = command == "NICK";
                let mut indexes = Vec::new();
                for index in 1..self.buffers.len() {
                    let query = self.channel_target(&self.buffers[index].name).is_none()
                        && same(&self.buffers[index].name, nick, self.mapping());
                    let user = self.remove_user(index, nick);
                    if user.is_none() && !query {
                        continue;
                    }
                    if rename && !first.is_empty() {
                        if let Some(user) = user {
                            let (prefix, _) = user_parts(&user, self.prefixes().1);
                            self.upsert_user(index, &format!("{prefix}{first}"));
                        }
                        if query && self.find(first).is_none_or(|other| other == index) {
                            self.buffers[index].name = first.into();
                        }
                    }
                    indexes.push(index);
                }
                if rename && own && !first.is_empty() {
                    self.nick = first.into();
                    if indexes.is_empty() {
                        indexes.push(STATUS);
                    }
                }
                let text = if rename {
                    format!("{nick} is now known as {first}")
                } else {
                    with_reason(format!("{nick} quit"), params.first().map(String::as_str))
                };
                indexes
                    .into_iter()
                    .map(|index| event(index, text.clone()))
                    .collect()
            }
            "TOPIC" | "331" | "332" => {
                let (channel, topic) = match command.as_str() {
                    "331" => (second, ""),
                    "332" => (second, params.get(2).map_or("", String::as_str)),
                    _ => (first, second),
                };
                if channel.is_empty() {
                    return Vec::new();
                }
                let index = self.ensure(channel);
                self.buffers[index].topic = topic.into();
                if command == "TOPIC" {
                    let text = if topic.is_empty() {
                        format!("{nick} cleared the topic")
                    } else {
                        format!("{nick} changed the topic to: {topic}")
                    };
                    vec![event(index, text)]
                } else {
                    Vec::new()
                }
            }
            "MODE" if !first.is_empty() => {
                let index = self
                    .channel_target(first)
                    .map_or(STATUS, |channel| self.ensure(channel));
                if index != STATUS {
                    self.user_modes(index, second, params.get(2..).unwrap_or_default());
                }
                vec![event(index, format!("Mode: {}", params.join(" ")))]
            }
            "INVITE" => vec![event(STATUS, format!("{nick} invited {first} to {second}"))],
            "ERROR" | "FAIL" => {
                vec![(
                    STATUS,
                    make_line(Some(wire), nick, params.join(" "), Kind::Error),
                )]
            }
            "WARN" | "NOTE" => vec![event(STATUS, params.join(" "))],
            "PING" | "PONG" | "CAP" | "AUTHENTICATE" | "TAGMSG" | "333" => Vec::new(),
            _ if command.len() == 3 && command.bytes().all(|byte| byte.is_ascii_digit()) => {
                let kind = if command.as_bytes()[0] >= b'4' && command.as_bytes()[0] <= b'5' {
                    Kind::Error
                } else {
                    Kind::Event
                };
                let text = params
                    .iter()
                    .skip(1)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(" ");
                let line = make_line(Some(wire), nick, text, kind);
                // These denials name the channel immediately after our nick.
                // Keep Status intact and never create a tab from an error.
                if matches!(command.as_str(), "404" | "442" | "482")
                    && let Some(channel) = self.channel_target(second)
                    && let Some(index) = self.find(channel)
                {
                    return vec![(STATUS, line.clone()), (index, line)];
                }
                vec![(STATUS, line)]
            }
            _ => Vec::new(),
        }
    }

    fn names(&mut self, command: &str, params: &[String]) {
        if command == "353" {
            let [_, _, channel, users, ..] = params else {
                return;
            };
            let index = self.ensure(channel);
            let key = format!("{NAMES_REPLY}{index}");
            if self.support.insert(key, String::new()).is_none() {
                self.buffers[index].users.clear();
            }
            for user in users.split_whitespace() {
                let (prefix, nick) = user_parts(user, self.prefixes().1);
                self.upsert_user(index, &format!("{prefix}{}", source(nick)));
            }
        } else if let Some(index) = params.get(1).and_then(|channel| self.find(channel)) {
            self.support.remove(&format!("{NAMES_REPLY}{index}"));
        }
    }

    fn user_position(&self, index: usize, nick: &str) -> Option<usize> {
        let symbols = self.prefixes().1;
        self.buffers[index]
            .users
            .iter()
            .position(|user| same(user_parts(user, symbols).1, nick, self.mapping()))
    }

    fn upsert_user(&mut self, index: usize, user: &str) {
        let (_, nick) = user_parts(user, self.prefixes().1);
        if nick.is_empty() {
            return;
        }
        if let Some(position) = self.user_position(index, nick) {
            self.buffers[index].users[position] = user.into();
        } else {
            self.buffers[index].users.push(user.into());
        }
    }

    fn remove_user(&mut self, index: usize, nick: &str) -> Option<String> {
        let position = self.user_position(index, nick)?;
        Some(self.buffers[index].users.remove(position))
    }

    fn user_modes(&mut self, index: usize, modes: &str, args: &[String]) {
        let (prefix_modes, symbols) = self.prefixes();
        let symbols = symbols.to_owned();
        let prefix_modes = prefix_modes.to_owned();
        let mut groups = self
            .support
            .get("CHANMODES")
            .map_or("beI,k,l,imnst", String::as_str)
            .split(',');
        let always = format!(
            "{}{}",
            groups.next().unwrap_or(""),
            groups.next().unwrap_or("")
        );
        let on_add = groups.next().unwrap_or("").to_owned();
        let mut add = true;
        let mut args = args.iter();
        for mode in modes.chars() {
            match mode {
                '+' => add = true,
                '-' => add = false,
                mode => {
                    let symbol = prefix_modes
                        .chars()
                        .position(|prefix_mode| prefix_mode == mode)
                        .and_then(|position| symbols.chars().nth(position));
                    if let Some(symbol) = symbol {
                        let Some(position) =
                            args.next().and_then(|nick| self.user_position(index, nick))
                        else {
                            continue;
                        };
                        let user = &mut self.buffers[index].users[position];
                        let (prefix, nick) = user_parts(user, &symbols);
                        let mut new_user: String = symbols
                            .chars()
                            .filter(|&current| {
                                if current == symbol {
                                    add
                                } else {
                                    prefix.contains(current)
                                }
                            })
                            .collect();
                        new_user.push_str(nick);
                        *user = new_user;
                    } else if always.contains(mode) || (add && on_add.contains(mode)) {
                        args.next();
                    }
                }
            }
        }
    }
}

fn make_line(wire: Option<&Wire>, nick: &str, text: String, kind: Kind) -> Line {
    let time = wire
        .and_then(|wire| {
            wire.tags
                .get("time")
                .or_else(|| wire.tags.get("znc.in/server-time-iso"))
        })
        .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
        .map_or_else(Local::now, |time| time.with_timezone(&Local))
        .format("%H:%M")
        .to_string();
    Line {
        time,
        nick: nick.into(),
        text,
        kind,
        highlight: false,
    }
}

fn source(prefix: &str) -> &str {
    prefix.split(['!', '@']).next().unwrap_or("")
}

fn user_parts<'a>(user: &'a str, symbols: &str) -> (&'a str, &'a str) {
    let nick = user.trim_start_matches(|c| symbols.contains(c));
    user.split_at(user.len() - nick.len())
}

fn with_reason(mut text: String, reason: Option<&str>) -> String {
    if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
        text.push_str(" (");
        text.push_str(reason);
        text.push(')');
    }
    text
}

fn fold(character: char, mapping: &str) -> char {
    match (character, mapping) {
        ('[', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '{',
        (']', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '}',
        ('\\', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '|',
        ('^', "rfc1459") => '~',
        _ => character.to_ascii_lowercase(),
    }
}

fn same(left: &str, right: &str, mapping: &str) -> bool {
    left.chars()
        .map(|c| fold(c, mapping))
        .eq(right.chars().map(|c| fold(c, mapping)))
}

fn mentions(text: &str, nick: &str, mapping: &str) -> bool {
    fn nick_character(c: char) -> bool {
        c.is_alphanumeric() || "-[]\\`_^{|}~".contains(c)
    }
    !nick.is_empty()
        && text
            .split(|c| !nick_character(c))
            .any(|word| same(word, nick, mapping))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(session: &mut Session, line: &str) -> Vec<(usize, Line)> {
        let wire = crate::network::parse(line).unwrap();
        session.receive_highlights(NetEvent::Message(wire), None, &["alert".into()])
    }

    #[test]
    fn channel_denials_also_reach_only_the_named_open_channel() {
        let mut session = Session::new("network", "Me");
        receive(&mut session, ":Me!u@h JOIN #dock");
        receive(&mut session, ":Me!u@h JOIN #other");
        let dock = session.find("#dock").unwrap();
        for code in ["482", "404", "442"] {
            let lines = receive(&mut session, &format!(":srv {code} Me #DOCK :Denied"));
            assert_eq!(lines.len(), 2);
            assert_eq!((lines[0].0, lines[1].0), (STATUS, dock));
            assert!(lines.iter().all(|(_, line)| line.kind == Kind::Error));
            assert_eq!(lines[1].1.text, "#DOCK Denied");
        }
        session.ensure("Guest");
        for raw in [
            ":srv 482 Me #unknown :Denied",
            ":srv 482 Me Guest :Denied",
            ":srv 481 Me :No privileges",
        ] {
            let lines = receive(&mut session, raw);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].0, STATUS);
        }
        assert!(session.find("#unknown").is_none());
    }

    #[test]
    fn nested_replay_is_display_only_and_cannot_redirect_messages() {
        let mut session = Session::new("network", "Me");
        receive(&mut session, ":Me!u@h JOIN #safe");
        receive(&mut session, ":friend!u@h JOIN #safe");
        let index = session.find("#safe").unwrap();
        let unread = session.buffers[index].unread;
        let users = session.buffers[index].users.clone();
        receive(&mut session, ":srv BATCH +outer chathistory #safe");
        receive(&mut session, "@batch=outer :srv BATCH +inner another-type");
        assert!(receive(&mut session, "@batch=inner :Me!u@h NICK Other").is_empty());
        assert!(receive(&mut session, "@batch=inner :op!u@h KICK #safe Me :old").is_empty());
        assert!(
            receive(
                &mut session,
                "@batch=inner :friend!u@h PRIVMSG #else :alert"
            )
            .is_empty()
        );
        let lines = receive(
            &mut session,
            "@batch=inner :friend!u@h PRIVMSG #safe :alert Me",
        );
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].1.highlight);
        assert_eq!(session.buffers[index].unread, unread);
        assert_eq!(session.buffers[index].users, users);
        assert_eq!(session.nick, "Me");
        receive(&mut session, ":srv BATCH -outer");
        assert!(receive(&mut session, "@batch=inner :friend!u@h PRIVMSG #safe :late").is_empty());
        assert!(session.find("#else").is_none());
    }

    #[test]
    fn history_tracking_is_bounded_and_clears_on_disconnect() {
        let mut session = Session::new("network", "Me");
        for i in 0..(MAX_HISTORY_BATCHES + 4) {
            receive(&mut session, &format!(":srv BATCH +{i} chathistory #safe"));
        }
        assert_eq!(session.support.len(), MAX_HISTORY_BATCHES);
        session.receive_highlights(NetEvent::Offline, None, &[]);
        assert!(session.support.is_empty());
        assert!(receive(&mut session, "@batch=0 :friend!u@h PRIVMSG #safe :old").is_empty());
    }
}
