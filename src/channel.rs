use crate::{
    model::{Session, Wire},
    plugins::{Scope, unsafe_display_char},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 510; // IRC's 512 bytes include the terminating CRLF.
const MAX_BANS: usize = 128;
const MAX_QUERIES: usize = 16;
const QUERY_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_CHANNELS: usize = 1024;
const DIRECTORY_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub scope: Scope,
    pub nick: String,
    pub revision: u64,
}

impl Target {
    pub fn lab(&self) -> bool {
        self.scope.key.0 == 0
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Bans,
    Topic,
    Modes,
    Members,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MemberAction {
    Kick(String),
    Prefix { add: bool, mode: char },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Ban {
        add: bool,
        mask: String,
    },
    Topic(String),
    Mode {
        add: bool,
        mode: char,
        value: Option<String>,
    },
    Member {
        nick: String,
        action: MemberAction,
    },
}

impl Change {
    pub fn member(input: &str) -> Result<Self, String> {
        if input.chars().any(unsafe_display_char) {
            return Err("Member action contains an unsupported character.".into());
        }
        let (verb, rest) = split_word(input.trim());
        let (nick, reason) = split_word(rest);
        let action = match verb.to_ascii_lowercase().as_str() {
            "kick" => MemberAction::Kick(reason.into()),
            verb @ ("op" | "deop" | "voice" | "devoice") if reason.is_empty() => {
                MemberAction::Prefix {
                    add: !verb.starts_with("de"),
                    mode: if verb.ends_with("op") { 'o' } else { 'v' },
                }
            }
            _ => return Err("Enter kick, op, deop, voice or devoice followed by a nick.".into()),
        };
        Ok(Self::Member {
            nick: nick.into(),
            action,
        })
    }

    pub fn mode(input: &str) -> Result<Self, String> {
        if input.chars().any(unsafe_display_char) {
            return Err("Mode input contains an unsupported character.".into());
        }
        let mut words = input.split_whitespace();
        let mut chars = words.next().unwrap_or_default().chars();
        let sign = chars.next();
        let mode = chars.next();
        let value = words.next().map(str::to_owned);
        match (sign, mode, chars.next(), words.next()) {
            (Some(sign @ ('+' | '-')), Some(mode), None, None) if mode.is_ascii_alphabetic() => {
                Ok(Self::Mode {
                    add: sign == '+',
                    mode,
                    value,
                })
            }
            _ => Err("Enter one signed channel mode, such as +m or +l 40.".into()),
        }
    }

    pub fn line(&self, target: &Target, session: &Session) -> Result<String, String> {
        let channel = &target.scope.channel;
        if !atom(channel) || session.channel_target(channel) != Some(channel.as_str()) {
            return Err("Invalid channel target.".into());
        }
        let rules = Rules::new(session);
        let line = match self {
            Self::Topic(topic) => {
                if topic.chars().any(unsafe_display_char) {
                    return Err(
                        "Topics cannot contain control or direction-changing characters.".into(),
                    );
                }
                if let Some(limit) = session
                    .support
                    .get("TOPICLEN")
                    .and_then(|n| n.parse::<usize>().ok())
                    && topic.len() > limit
                {
                    return Err(format!("This server limits topics to {limit} bytes."));
                }
                format!("TOPIC {channel} :{topic}")
            }
            Self::Ban { add, mask } => {
                if rules.group('b') != Some(0) {
                    return Err("This server does not advertise channel ban lists.".into());
                }
                if !atom(mask) {
                    return Err(
                        "Enter one ban mask without spaces, commas or a leading colon.".into(),
                    );
                }
                format!("MODE {channel} {}b {mask}", sign(*add))
            }
            Self::Mode { add, mode, value } => {
                let parameter =
                    match rules.group(*mode) {
                        Some(1) => true,
                        Some(2) => *add,
                        Some(3) => false,
                        _ => return Err(
                            "Choose an advertised channel setting. Edit ban masks on the Bans tab."
                                .into(),
                        ),
                    };
                match (parameter, value) {
                    (true, Some(value)) if atom(value) => {}
                    (true, _) => return Err("This mode needs one space-free parameter.".into()),
                    (false, Some(_)) => return Err("This mode does not take a parameter.".into()),
                    (false, None) => {}
                }
                if *mode == 'l'
                    && *add
                    && !value
                        .as_deref()
                        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|n| n.parse::<u32>().ok())
                        .is_some_and(|n| n > 0)
                {
                    return Err("A channel limit must be a positive integer.".into());
                }
                let suffix = value.as_ref().map_or_else(String::new, |v| format!(" {v}"));
                format!("MODE {channel} {}{mode}{suffix}", sign(*add))
            }
            Self::Member { nick, action } => {
                whois_line(session, nick)?;
                let index = target.scope.key.1;
                let member = session
                    .buffers
                    .get(index)
                    .filter(|buffer| rules.same(channel, &buffer.name))
                    .and_then(|buffer| {
                        buffer.users.iter().find_map(|user| {
                            let member = session.member_nick(user);
                            rules.same(member, nick).then_some(member)
                        })
                    })
                    .ok_or("The nickname is not in the current member list.")?;
                whois_line(session, member)?;
                match action {
                    MemberAction::Kick(reason) => {
                        if reason.chars().any(unsafe_display_char) {
                            return Err("Kick reason contains an unsupported character.".into());
                        }
                        if reason.is_empty() {
                            format!("KICK {channel} {member}")
                        } else {
                            format!("KICK {channel} {member} :{reason}")
                        }
                    }
                    MemberAction::Prefix { add, mode } => {
                        if !matches!(mode, 'o' | 'v') || !rules.prefixes.contains(*mode) {
                            return Err("This server does not advertise that member mode.".into());
                        }
                        format!("MODE {channel} {}{mode} {member}", sign(*add))
                    }
                }
            }
        };
        checked_line(line)
    }
}

fn split_word(input: &str) -> (&str, &str) {
    let (word, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    (word, rest.trim_start())
}

fn checked_line(line: String) -> Result<String, String> {
    if line.len() > MAX_LINE {
        return Err(format!("The IRC command exceeds {MAX_LINE} bytes."));
    }
    Ok(line)
}

fn sign(add: bool) -> char {
    if add { '+' } else { '-' }
}

fn atom(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_LINE
        && !value.starts_with(':')
        && !value.contains(',')
        && !value
            .chars()
            .any(|c| c.is_whitespace() || unsafe_display_char(c))
}

pub(crate) fn visible(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        let ch = if unsafe_display_char(ch) { '�' } else { ch };
        if result.len() + ch.len_utf8() > MAX_LINE {
            result.push('…');
            break;
        }
        result.push(ch);
    }
    result
}

struct Rules<'a> {
    groups: [&'a str; 4],
    prefixes: &'a str,
    mapping: &'a str,
}

impl<'a> Rules<'a> {
    fn new(session: &'a Session) -> Self {
        let mut groups = session
            .support
            .get("CHANMODES")
            .map_or("beI,k,l,imnst", String::as_str)
            .split(',');
        let prefixes = match session.support.get("PREFIX").map(String::as_str) {
            Some("") => "",
            Some(raw) => raw
                .strip_prefix('(')
                .and_then(|s| s.split_once(')'))
                .map_or("ov", |(modes, _)| modes),
            None => "ov",
        };
        Self {
            groups: std::array::from_fn(|_| groups.next().unwrap_or_default()),
            prefixes,
            mapping: session
                .support
                .get("CASEMAPPING")
                .map_or("rfc1459", String::as_str),
        }
    }

    fn group(&self, mode: char) -> Option<usize> {
        (!self.prefixes.contains(mode))
            .then(|| self.groups.iter().position(|g| g.contains(mode)))?
    }

    fn same(&self, a: &str, b: &str) -> bool {
        let fold = |ch: char| match (ch, self.mapping) {
            ('[', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '{',
            (']', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '}',
            ('\\', "rfc1459" | "strict-rfc1459" | "rfc1459-strict") => '|',
            ('^', "rfc1459") => '~',
            _ => ch.to_ascii_lowercase(),
        };
        a.chars().map(fold).eq(b.chars().map(fold))
    }
}

pub(crate) fn supports_flag(session: &Session, mode: char) -> bool {
    Rules::new(session).group(mode) == Some(3)
}

pub(crate) fn join_line(session: &Session, channel: &str) -> Result<String, String> {
    if !atom(channel)
        || channel.chars().count() < 2
        || session.channel_target(channel) != Some(channel)
    {
        return Err("Invalid channel name.".into());
    }
    checked_line(format!("JOIN {channel}"))
}

pub(crate) fn whois_line(session: &Session, nick: &str) -> Result<String, String> {
    if !atom(nick)
        || nick.starts_with(['-', '/'])
        || nick.contains(['*', '?', '!', '@', ':'])
        || session.channel_target(nick).is_some()
    {
        return Err("Enter one nickname without wildcards.".into());
    }
    checked_line(format!("WHOIS {nick}"))
}

pub(crate) struct ListedChannel {
    pub name: String,
    pub users: u32,
    pub topic: String,
}

#[derive(Default)]
pub(crate) struct ChannelList {
    rows: BTreeMap<String, ListedChannel>,
    pub truncated: bool,
}

impl ChannelList {
    fn add(&mut self, session: &Session, name: &str, users: u32, topic: &str) {
        let key = session.casefold(name);
        if self.rows.contains_key(&key) {
            return;
        }
        if self.rows.len() == MAX_CHANNELS {
            self.truncated = true;
            return;
        }
        self.rows.insert(
            key,
            ListedChannel {
                name: name.into(),
                users,
                topic: visible(topic),
            },
        );
    }

    pub fn search(&self, session: &Session, query: &str) -> Vec<&ListedChannel> {
        let name = session.casefold(query);
        let topic = query.to_lowercase();
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|(key, row)| key.contains(&name) || row.topic.to_lowercase().contains(&topic))
            .map(|(_, row)| row)
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.users));
        rows
    }

    pub fn contains(&self, session: &Session, channel: &str) -> bool {
        self.rows.contains_key(&session.casefold(channel))
    }
}

pub(crate) struct WhoisCard {
    pub nick: String,
    pub fields: BTreeMap<&'static str, String>,
}

impl WhoisCard {
    fn new(nick: String) -> Self {
        Self {
            nick,
            fields: BTreeMap::new(),
        }
    }

    fn field(&mut self, name: &'static str, value: &str) {
        if !value.is_empty() {
            self.fields.insert(name, visible(value));
        }
    }

    fn channels(&mut self, channels: &str) {
        let field = self.fields.entry("Channels").or_default();
        if field.len() < MAX_LINE {
            if !field.is_empty() {
                field.push(' ');
            }
            field.push_str(channels);
            *field = visible(field);
        }
    }
}

#[derive(Default)]
pub(crate) enum ReplyStatus {
    #[default]
    Idle,
    Waiting(Instant),
    Complete,
    Error(String),
}

impl ReplyStatus {
    pub fn notice(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Waiting(time) if time.elapsed() >= DIRECTORY_TIMEOUT => {
                "No end reply yet. A new request can start once this reply ends or you reconnect."
            }
            Self::Waiting(_) => "Waiting for the server…",
            Self::Complete => "",
            Self::Error(error) => error,
        }
    }

    /// Used by the UI timer to repaint when the deadline expires.
    pub fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Waiting(time) => Some(*time + DIRECTORY_TIMEOUT),
            _ => None,
        }
    }
}

pub(crate) enum DirectoryData {
    List(ChannelList),
    Whois(WhoisCard),
}

pub(crate) struct DirectoryView {
    network: usize,
    pub data: DirectoryData,
    pub status: ReplyStatus,
    serial: u64,
}

struct DirectoryRequest {
    network: usize,
    recipient: String,
    nick: Option<String>,
    serial: u64,
}

#[derive(Default)]
pub(crate) struct DirectoryReplies {
    pub view: Option<DirectoryView>,
    pending: Vec<DirectoryRequest>,
    serial: u64,
}

impl DirectoryReplies {
    pub fn view(&self, network: usize) -> Option<&DirectoryView> {
        self.view.as_ref().filter(|view| view.network == network)
    }

    pub fn can_request(
        &self,
        network: usize,
        session: &Session,
        nick: Option<&str>,
    ) -> Result<(), String> {
        if self.pending.iter().any(|request| {
            request.network == network
                && match (request.nick.as_deref(), nick) {
                    (None, None) => true,
                    (Some(pending), Some(nick)) => session.same_name(pending, nick),
                    _ => false,
                }
        }) {
            return Err("A request of this type is still open on this connection.".into());
        }
        if self.pending.len() >= MAX_QUERIES {
            return Err("Too many outstanding directory requests.".into());
        }
        Ok(())
    }

    pub fn open(&mut self, network: usize, nick: Option<&str>) {
        self.serial = self.serial.wrapping_add(1);
        let data = match nick {
            Some(nick) => DirectoryData::Whois(WhoisCard::new(nick.into())),
            None => DirectoryData::List(ChannelList::default()),
        };
        self.view = Some(DirectoryView {
            network,
            data,
            status: ReplyStatus::Idle,
            serial: self.serial,
        });
    }

    pub fn clear(&mut self) {
        self.view = None;
    }

    pub fn sent(&mut self, recipient: &str) {
        let Some(view) = self.view.as_mut() else {
            return;
        };
        let nick = match &view.data {
            DirectoryData::List(_) => None,
            DirectoryData::Whois(card) => Some(card.nick.clone()),
        };
        self.pending.push(DirectoryRequest {
            network: view.network,
            recipient: recipient.into(),
            nick,
            serial: view.serial,
        });
        view.status = ReplyStatus::Waiting(Instant::now());
    }

    pub fn lab(&mut self, session: &Session) {
        let Some(view) = self.view.as_mut() else {
            return;
        };
        match &mut view.data {
            DirectoryData::List(list) => {
                for buffer in &session.buffers {
                    if join_line(session, &buffer.name).is_ok() {
                        list.add(
                            session,
                            &buffer.name,
                            buffer.users.len() as u32,
                            &buffer.topic,
                        );
                    }
                }
            }
            DirectoryData::Whois(card) => {
                let mut found = session.same_name(&session.nick, &card.nick);
                for buffer in &session.buffers {
                    if join_line(session, &buffer.name).is_ok()
                        && buffer
                            .users
                            .iter()
                            .any(|user| session.same_name(session.member_nick(user), &card.nick))
                    {
                        found = true;
                        card.channels(&buffer.name);
                    }
                }
                if !found {
                    view.status = ReplyStatus::Error("No such nickname in the Lab.".into());
                    return;
                }
                card.field("Server", "iarsee Lab · local preview");
                card.field("Real name", "Sample Lab participant");
            }
        }
        view.status = ReplyStatus::Complete;
    }

    fn disconnect(&mut self, network: usize) {
        self.pending.retain(|request| request.network != network);
        if self
            .view
            .as_ref()
            .is_some_and(|view| view.network == network)
        {
            self.clear();
        }
    }

    fn receive(&mut self, network: usize, session: &Session, wire: &Wire) -> bool {
        let command = wire.command.as_str();
        let list = matches!(command, "321" | "322" | "323");
        let whois = matches!(
            command,
            "276"
                | "301"
                | "307"
                | "311"
                | "312"
                | "313"
                | "317"
                | "318"
                | "319"
                | "320"
                | "330"
                | "335"
                | "338"
                | "378"
                | "379"
                | "401"
                | "402"
                | "671"
        );
        let arg = |i| wire.params.get(i).map_or("", String::as_str);
        let failed_command = matches!(command, "421" | "461" | "263" | "FAIL");
        let failed_list = failed_command
            && (arg(1).eq_ignore_ascii_case("LIST")
                || command == "FAIL" && arg(0).eq_ignore_ascii_case("LIST"));
        let failed_whois = failed_command
            && (arg(1).eq_ignore_ascii_case("WHOIS")
                || command == "FAIL" && arg(0).eq_ignore_ascii_case("WHOIS"));
        if !list && !whois && !failed_list && !failed_whois {
            return false;
        }
        let Some(index) = self.pending.iter().position(|request| {
            request.network == network
                && (command == "FAIL"
                    || session.same_name(&request.recipient, arg(0))
                    || session.same_name(&session.nick, arg(0)))
                && match &request.nick {
                    Some(nick) => failed_whois || whois && session.same_name(nick, arg(1)),
                    None => failed_list || list,
                }
        }) else {
            return false;
        };
        let failed = failed_list || failed_whois || matches!(command, "401" | "402");
        // A WHOIS error commonly precedes 318. Drain that terminator rather
        // than letting it finish a newer card for the same nick.
        let finished = failed_list || failed_whois || matches!(command, "318" | "323");
        let serial = self.pending[index].serial;
        if finished {
            self.pending.remove(index);
        }
        let Some(view) = self.view.as_mut().filter(|view| view.serial == serial) else {
            return true;
        };
        if failed {
            view.status = ReplyStatus::Error(visible(
                wire.params
                    .last()
                    .map_or("The server rejected the request.", String::as_str),
            ));
            return true;
        }
        if finished {
            if !matches!(view.status, ReplyStatus::Error(_)) {
                view.status = ReplyStatus::Complete;
            }
            return true;
        }
        match &mut view.data {
            DirectoryData::List(rows) => {
                if command == "322"
                    && join_line(session, arg(1)).is_ok()
                    && let Ok(users) = arg(2).parse()
                {
                    rows.add(session, arg(1), users, arg(3));
                }
            }
            DirectoryData::Whois(card) => match command {
                "311" if wire.params.len() >= 6 => {
                    card.nick = visible(arg(1));
                    card.field("User and host", &format!("{}@{}", arg(2), arg(3)));
                    card.field("Real name", arg(5));
                }
                "301" => card.field("Away", arg(2)),
                "307" => card.field("Account", "Identified"),
                "312" => card.field("Server", arg(2)),
                "313" => card.field("IRC operator", arg(2)),
                "317" => {
                    if let Ok(seconds) = arg(2).parse::<u64>() {
                        card.field("Idle", &format!("{seconds} seconds"));
                    }
                    if let Ok(seconds) = arg(3).parse::<i64>()
                        && let Some(date) = chrono::DateTime::from_timestamp(seconds, 0)
                    {
                        card.field(
                            "Signed on",
                            &date
                                .with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string(),
                        );
                    }
                }
                "319" => card.channels(arg(2)),
                "330" => card.field("Account", arg(2)),
                "671" => card.field("Connection", arg(2)),
                _ => {}
            },
        }
        true
    }
}

#[derive(Clone)]
pub(crate) struct Ban {
    pub mask: String,
    pub setter: String,
    pub timestamp: Option<i64>,
}

#[derive(Default)]
pub(crate) struct BanList {
    pub rows: Vec<Ban>,
    pub truncated: bool,
}

impl BanList {
    fn add(&mut self, row: Ban) {
        if self.rows.iter().any(|old| old.mask == row.mask) {
            return;
        }
        if self.rows.len() < MAX_BANS {
            self.rows.push(row);
        } else {
            self.truncated = true;
        }
    }

    fn remove(&mut self, mask: &str) {
        self.rows.retain(|row| row.mask != mask);
    }
}

#[derive(Default)]
pub(crate) struct Modes {
    pub active: std::collections::BTreeSet<char>,
    pub limit: Option<u32>,
}

impl Modes {
    fn apply(&mut self, add: bool, mode: char, value: Option<&str>) {
        if add {
            self.active.insert(mode);
        } else {
            self.active.remove(&mode);
        }
        if mode == 'l' {
            self.limit = value.filter(|_| add).and_then(|v| v.parse().ok());
        }
    }
}

pub(crate) struct Review {
    pub change: Change,
    pub line: String,
}

pub(crate) struct Editor {
    pub target: Target,
    pub tab: Tab,
    pub review: Option<Review>,
    pub notice: String,
    pub topic: String,
    pub topic_setter: String,
    pub topic_timestamp: Option<i64>,
    pub modes: Option<Modes>,
    pub bans: Option<BanList>,
    pub page: usize,
    id: u64,
}

impl Editor {
    fn new(target: Target, topic: &str, id: u64) -> Self {
        let mut editor = Self {
            target,
            tab: Tab::Bans,
            review: None,
            notice: String::new(),
            topic: visible(topic),
            topic_setter: String::new(),
            topic_timestamp: None,
            modes: None,
            bans: None,
            page: 0,
            id,
        };
        if editor.target.lab() {
            editor.modes = Some(Modes {
                active: ['n', 't'].into(),
                limit: None,
            });
            editor.topic_setter = "switchboard".into();
            let mut bans = BanList::default();
            for (mask, setter, timestamp) in [
                ("*!*@flood.example", "switchboard", 1_789_170_600),
                ("relay-?*!*@*.noise.example", "nova", 1_789_167_300),
                ("$a:throwaway", "switchboard", 1_789_159_800),
            ] {
                bans.add(Ban {
                    mask: mask.into(),
                    setter: setter.into(),
                    timestamp: Some(timestamp),
                });
            }
            editor.bans = Some(bans);
        }
        editor
    }

    pub fn apply_lab(&mut self, change: Change) {
        debug_assert!(self.target.lab());
        match change {
            Change::Topic(topic) => {
                self.topic = topic;
                self.topic_setter = self.target.nick.clone();
                self.topic_timestamp = None;
            }
            Change::Ban { add, mask } => {
                let list = self.bans.get_or_insert_with(BanList::default);
                if add {
                    list.add(Ban {
                        mask,
                        setter: self.target.nick.clone(),
                        timestamp: None,
                    });
                } else {
                    list.remove(&mask);
                }
            }
            Change::Mode { add, mode, value } => self
                .modes
                .get_or_insert_with(Modes::default)
                .apply(add, mode, value.as_deref()),
            Change::Member { .. } => {}
        }
        self.notice = "Applied in the Lab.".into();
    }
}

struct BanQuery {
    target: Target,
    editor_id: u64,
    started: Instant,
    list: BanList,
    changed: bool,
}

#[derive(Default)]
pub(crate) struct Manager {
    pub editor: Option<Editor>,
    pub directory: DirectoryReplies,
    queries: Vec<BanQuery>,
    serial: u64,
}

impl Manager {
    pub fn open(&mut self, target: Target, topic: &str) {
        if let Some(editor) = &mut self.editor
            && editor.target.scope == target.scope
            && editor.target.nick == target.nick
        {
            editor.target = target;
            editor.tab = Tab::Bans;
            editor.review = None;
            editor.notice.clear();
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        self.editor = Some(Editor::new(target, topic, self.serial));
    }

    pub fn disconnect(&mut self, network: usize) {
        self.directory.disconnect(network);
        self.queries.retain(|q| q.target.scope.key.0 != network);
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.target.scope.key.0 == network)
        {
            self.editor = None;
        }
    }

    /// Plan one read-only query per populated IRC reply stream.
    pub fn queries(&mut self, session: &Session) -> Vec<(&'static str, Result<String, String>)> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        let target = &editor.target;
        if target.lab() {
            return Vec::new();
        }
        let channel = &target.scope.channel;
        let mut commands = vec![
            ("topic", checked_line(format!("TOPIC {channel}"))),
            ("modes", checked_line(format!("MODE {channel}"))),
        ];
        self.queries.retain(|q| q.started.elapsed() < QUERY_TIMEOUT);
        if Rules::new(session).group('b') == Some(0) && self.pending().is_none() {
            commands.push((
                "bans",
                if self.queries.len() < MAX_QUERIES {
                    checked_line(format!("MODE {channel} +b"))
                } else {
                    Err("Too many outstanding ban list queries.".into())
                },
            ));
        }
        commands
    }

    pub fn ban_query_sent(&mut self) {
        if self.queries.len() < MAX_QUERIES
            && self.pending().is_none()
            && let Some(editor) = &self.editor
            && !editor.target.lab()
        {
            self.queries.push(BanQuery {
                target: editor.target.clone(),
                editor_id: editor.id,
                started: Instant::now(),
                list: BanList::default(),
                changed: false,
            });
        }
    }

    pub fn ban_status(&self) -> Option<&'static str> {
        self.pending().map(|query| {
            if query.started.elapsed() >= QUERY_TIMEOUT {
                "No end-of-list reply. Select Refresh to try again."
            } else {
                "Waiting for the server’s ban list…"
            }
        })
    }

    fn pending(&self) -> Option<&BanQuery> {
        let target = &self.editor.as_ref()?.target;
        self.queries.iter().find(|q| q.target.scope == target.scope)
    }

    /// `true` means this editor consumed a 324/367/368 that would otherwise
    /// appear in Status. TOPIC/331/332 still belong to the ordinary Session too.
    pub fn receive(&mut self, network: usize, session: &Session, wire: &Wire) -> bool {
        if network == 0 || wire.prefix.is_empty() || wire.tags.contains_key("batch") {
            return false;
        }
        if self.directory.receive(network, session, wire) {
            return true;
        }
        let rules = Rules::new(session);
        let command = wire.command.as_str();
        let arg = |i: usize| wire.params.get(i).map_or("", String::as_str);
        let source = wire.prefix.split(['!', '@']).next().unwrap_or_default();
        let own_nick = command == "NICK" && rules.same(source, &session.nick);
        let departed = session.departed_channel(wire);
        if self.editor.as_ref().is_some_and(|e| {
            e.target.scope.key.0 == network
                && (own_nick
                    || departed == Some(e.target.scope.key.1)
                    || (session.is_own_join(wire) && rules.same(arg(0), &e.target.scope.channel)))
        }) {
            self.editor = None;
        }
        if own_nick || departed.is_some() {
            return false;
        }

        let numeric = command.len() == 3 && command.bytes().all(|b| b.is_ascii_digit());
        let channel = arg(if command == "441" {
            2
        } else {
            usize::from(numeric)
        });
        if !atom(channel) || session.channel_target(channel) != Some(channel) {
            return false;
        }
        let in_channel =
            |t: &Target| t.scope.key.0 == network && rules.same(&t.scope.channel, channel);
        let editor = self
            .editor
            .as_mut()
            .filter(|e| in_channel(&e.target) && e.target.nick == session.nick);

        if matches!(command, "367" | "368") {
            let Some(index) = self
                .queries
                .iter()
                .position(|q| in_channel(&q.target) && rules.same(&q.target.nick, arg(0)))
            else {
                return false;
            };
            if command == "367" {
                if atom(arg(2)) {
                    self.queries[index].list.add(Ban {
                        mask: arg(2).into(),
                        setter: visible(arg(3)),
                        timestamp: arg(4).parse().ok(),
                    });
                }
            } else {
                let query = self.queries.remove(index);
                if let Some(editor) = editor.filter(|e| e.id == query.editor_id) {
                    if query.changed {
                        editor.notice = "The ban list changed during refresh. Refresh again to get a full list.".into();
                    } else {
                        editor.bans = Some(query.list);
                        editor.page = 0;
                    }
                }
            }
            return true;
        }

        if numeric && (session.nick.is_empty() || !rules.same(arg(0), &session.nick)) {
            return false;
        }

        if command == "MODE" || command == "324" {
            let spec = arg(if numeric { 2 } else { 1 });
            let may_change_bans = !numeric && spec.contains('b') && rules.group('b') == Some(0);
            if may_change_bans {
                for query in self.queries.iter_mut().filter(|q| in_channel(&q.target)) {
                    query.changed = true;
                }
            }
            let Some(updates) = mode_updates(
                &rules,
                spec,
                wire.params
                    .get(if numeric { 3.. } else { 2.. })
                    .unwrap_or_default(),
            ) else {
                // An unknown mode can change where later parameters belong.
                // Don't display an earlier mode snapshot as current.
                if let Some(editor) = editor {
                    editor.modes = None;
                    if may_change_bans {
                        editor.bans = None;
                    }
                }
                return false;
            };
            let Some(editor) = editor else { return false };
            if numeric {
                editor.modes = Some(Modes::default());
            }
            for (add, mode, value) in updates {
                match rules.group(mode) {
                    Some(0) if !numeric && mode == 'b' => {
                        if let Some(list) = &mut editor.bans {
                            update_ban(list, add, value, source);
                        }
                    }
                    Some(1..=3) => {
                        if let Some(modes) = &mut editor.modes {
                            modes.apply(add, mode, value);
                        }
                    }
                    _ => {}
                }
            }
            return numeric;
        }

        let Some(editor) = editor else { return false };
        match command {
            "TOPIC" if wire.params.len() >= 2 => {
                editor.topic = visible(arg(1));
                editor.topic_setter = visible(source);
                editor.topic_timestamp = None;
            }
            "331" | "332" if wire.params.len() >= 3 => {
                editor.topic = if command == "332" {
                    visible(arg(2))
                } else {
                    String::new()
                };
                editor.topic_setter.clear();
                editor.topic_timestamp = None;
            }
            "333" if wire.params.len() >= 4 => {
                editor.topic_setter = visible(arg(2));
                editor.topic_timestamp = arg(3).parse().ok();
            }
            "403" | "441" | "442" | "467" | "477" | "478" | "482" | "489" | "696" => {
                let detail = wire.params.last().map_or("", String::as_str);
                editor.notice = format!("Server {command}: {}", visible(detail));
                if matches!(command, "403" | "442" | "477" | "482" | "489") {
                    self.queries.retain(|q| !in_channel(&q.target));
                }
            }
            _ => {}
        }
        false
    }
}

fn update_ban(list: &mut BanList, add: bool, mask: Option<&str>, source: &str) {
    if let Some(mask) = mask.filter(|mask| atom(mask)) {
        if add {
            list.add(Ban {
                mask: mask.into(),
                setter: visible(source),
                timestamp: None,
            });
        } else {
            list.remove(mask);
        }
    }
}

fn mode_updates<'a>(
    rules: &Rules,
    spec: &str,
    args: &'a [String],
) -> Option<Vec<(bool, char, Option<&'a str>)>> {
    if !spec.starts_with(['+', '-']) {
        return None;
    }
    let mut values = args.iter().map(String::as_str);
    let mut add = true;
    let mut updates = Vec::new();
    for mode in spec.chars() {
        match mode {
            '+' => add = true,
            '-' => add = false,
            mode if mode.is_ascii_alphabetic() => {
                let parameter = if rules.prefixes.contains(mode) {
                    true
                } else {
                    match rules.group(mode)? {
                        0 | 1 => true,
                        2 => add,
                        _ => false,
                    }
                };
                let value = if parameter {
                    Some(values.next()?)
                } else {
                    None
                };
                updates.push((add, mode, value));
            }
            _ => return None,
        }
    }
    values.next().is_none().then_some(updates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(network: usize) -> Target {
        Target {
            scope: Scope {
                key: (network, 1),
                network: "irc.example:6697".into(),
                channel: "#Test[".into(),
            },
            nick: "IrcNick".into(),
            revision: 1,
        }
    }

    fn session() -> Session {
        let mut session = Session::new("Example", "IrcNick");
        session.ensure("#Test[");
        session.online = true;
        session
    }

    fn wire(command: &str, params: &[&str]) -> Wire {
        Wire {
            prefix: "irc.example".into(),
            command: command.into(),
            params: params.iter().map(|param| (*param).into()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn changes_validate_shape_and_utf8_wire_length() {
        let target = target(1);
        let mut session = session();
        let line = |change: Change| change.line(&target, &session);
        assert_eq!(line(Change::Topic("".into())).unwrap(), "TOPIC #Test[ :");
        assert_eq!(
            line(Change::Topic("  a : topic  ".into())).unwrap(),
            "TOPIC #Test[ :  a : topic  "
        );
        assert!(line(Change::Topic("é".repeat(249))).is_err());
        assert!(line(Change::Topic("é".repeat(248))).is_ok());
        assert!(line(Change::Topic("hello\r\nMODE #Test[ +i".into())).is_err());
        assert!(line(Change::Topic("misleading\u{202e}".into())).is_err());
        for mask in ["", ":bad", "*!*@a,*!*@b", "a b", "mask\tcmd", "mask\0"] {
            assert!(
                line(Change::Ban {
                    add: true,
                    mask: mask.into()
                })
                .is_err(),
                "{mask:?}"
            );
        }
        assert_eq!(
            line(Change::Ban {
                add: false,
                mask: "$a:account".into()
            })
            .unwrap(),
            "MODE #Test[ -b $a:account"
        );
        assert!(Change::mode("+m\nMODE").is_err());
        assert!(Change::mode("+mt").is_err());
        for mode in [
            "+o nick",
            "+b *!*@host",
            "+l 0",
            "+l nope",
            "-l 40",
            "+m arg",
            "+k :key",
        ] {
            assert!(line(Change::mode(mode).unwrap()).is_err(), "{mode}");
        }
        assert_eq!(
            line(Change::mode("+l 40").unwrap()).unwrap(),
            "MODE #Test[ +l 40"
        );
        assert_eq!(
            line(Change::mode("-k old-key").unwrap()).unwrap(),
            "MODE #Test[ -k old-key"
        );
        session.support.insert("TOPICLEN".into(), "3".into());
        assert!(Change::Topic("éé".into()).line(&target, &session).is_err());
    }

    #[test]
    fn list_numeric_routing_uses_network_recipient_channel_and_terminator() {
        let session = session();
        let mut manager = Manager::default();
        manager.open(target(1), "");
        manager.ban_query_sent();
        assert!(!manager.receive(
            2,
            &session,
            &wire("367", &["IrcNick", "#Test[", "wrong net"])
        ));
        assert!(!manager.receive(
            1,
            &session,
            &wire("367", &["Someone", "#Test[", "*!*@wrong-nick"])
        ));
        assert!(!manager.receive(1, &session, &wire("368", &["IrcNick", "#Elsewhere", "end"])));
        let mut history = wire("367", &["IrcNick", "#Test[", "*!*@old"]);
        history.tags.insert("batch".into(), "history".into());
        assert!(!manager.receive(1, &session, &history));
        let row = wire(
            "367",
            &["ircnick", "#test{", "*!*@valid.example", "setter", "123"],
        );
        assert!(manager.receive(1, &session, &row));
        assert!(manager.receive(1, &session, &row));
        assert!(manager.editor.as_ref().unwrap().bans.is_none());
        assert!(manager.receive(1, &session, &wire("368", &["IrcNick", "#Test[", "end"])));
        let list = manager.editor.as_ref().unwrap().bans.as_ref().unwrap();
        assert_eq!(list.rows.len(), 1);
        assert_eq!(list.rows[0].mask, "*!*@valid.example");
        assert_eq!(list.rows[0].timestamp, Some(123));
        assert!(manager.ban_status().is_none());
        manager.ban_query_sent();
        assert!(manager.receive(1, &session, &wire("368", &["IrcNick", "#Test[", "end"])));
        assert!(
            manager
                .editor
                .as_ref()
                .unwrap()
                .bans
                .as_ref()
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn topic_and_modes_use_the_correct_parameter_offsets() {
        let session = session();
        let mut manager = Manager::default();
        manager.open(target(1), "");
        assert!(!manager.receive(1, &session, &wire("332", &["Someone", "#Test[", "other"])));
        assert!(!manager.receive(
            1,
            &session,
            &wire("332", &["IrcNick", "#Test[", "new topic"])
        ));
        assert!(!manager.receive(
            1,
            &session,
            &wire("333", &["IrcNick", "#Test[", "setter", "456"])
        ));
        assert!(manager.receive(
            1,
            &session,
            &wire("324", &["IrcNick", "#Test[", "+kln", "*", "40"])
        ));
        let editor = manager.editor.as_ref().unwrap();
        assert_eq!(editor.topic, "new topic");
        assert_eq!(editor.topic_setter, "setter");
        assert_eq!(editor.topic_timestamp, Some(456));
        assert_eq!(
            editor.modes.as_ref().unwrap().active,
            ['k', 'l', 'n'].into()
        );
        assert_eq!(editor.modes.as_ref().unwrap().limit, Some(40));
        assert!(!manager.receive(1, &session, &wire("MODE", &["#Test[", "+o-l+m", "user"])));
        assert!(!manager.receive(
            1,
            &session,
            &wire("331", &["IrcNick", "#Test[", "No topic"])
        ));
        let editor = manager.editor.as_ref().unwrap();
        assert_eq!(
            editor.modes.as_ref().unwrap().active,
            ['k', 'm', 'n'].into()
        );
        assert!(editor.topic.is_empty());
        assert!(editor.topic_setter.is_empty());
    }

    #[test]
    fn changing_bans_during_query_and_departures_do_not_publish_stale_state() {
        let session = session();
        let mut manager = Manager::default();
        let target = target(1);
        manager.open(target.clone(), "");
        manager.ban_query_sent();
        manager.receive(
            1,
            &session,
            &wire("MODE", &["#Test[", "+o+b", "operator", "*!*@host"]),
        );
        manager.receive(1, &session, &wire("368", &["IrcNick", "#Test[", "end"]));
        assert!(manager.editor.as_ref().unwrap().bans.is_none());
        manager.ban_query_sent();
        manager.receive(1, &session, &wire("KICK", &["#Test[", "ircnick"]));
        assert!(manager.editor.is_none());
        manager.open(target, "");
        assert!(manager.receive(1, &session, &wire("368", &["IrcNick", "#Test[", "end"])));
        assert!(manager.editor.as_ref().unwrap().bans.is_none());
        manager.ban_query_sent();
        manager.disconnect(1);
        assert!(manager.editor.is_none());
        assert!(manager.queries.is_empty());
    }

    #[test]
    fn nickname_change_invalidates_review_and_drains_old_replies() {
        let mut session = session();
        let mut manager = Manager::default();
        let mut target = target(1);
        manager.open(target.clone(), "");
        manager.ban_query_sent();
        let mut rename = wire("NICK", &["NewNick"]);
        rename.prefix = "IrcNick!user@host".into();
        manager.receive(1, &session, &rename);
        assert!(manager.editor.is_none());
        session.nick = "NewNick".into();
        target.nick = session.nick.clone();
        manager.open(target, "");
        assert_eq!(manager.queries(&session).len(), 2);
        assert!(manager.receive(1, &session, &wire("368", &["IrcNick", "#Test[", "end"])));
        assert!(manager.editor.as_ref().unwrap().bans.is_none());
        assert_eq!(manager.queries(&session).len(), 3);
    }

    #[test]
    fn lab_is_local_and_snapshots_are_bounded() {
        let session = session();
        let mut manager = Manager::default();
        manager.open(target(0), "Lab topic");
        assert!(manager.queries(&session).is_empty());
        let editor = manager.editor.as_mut().unwrap();
        editor.apply_lab(Change::Topic("Local only".into()));
        assert_eq!(editor.topic, "Local only");
        let list = editor.bans.as_mut().unwrap();
        for i in 0..(MAX_BANS * 2) {
            list.add(Ban {
                mask: format!("*!*@host{i}.example"),
                setter: String::new(),
                timestamp: None,
            });
        }
        assert_eq!(list.rows.len(), MAX_BANS);
        assert!(list.truncated);
    }

    #[test]
    fn list_search_is_bounded_and_keeps_one_row_per_channel() {
        let session = session();
        let mut replies = DirectoryReplies::default();
        replies.open(1, None);
        replies.sent(&session.nick);
        let row = wire("322", &["IrcNick", "#Test[", "42", "Solar radio"]);
        assert!(!replies.receive(2, &session, &row));
        assert!(replies.receive(1, &session, &row));
        assert!(replies.receive(
            1,
            &session,
            &wire("322", &["ircnick", "#test{", "10", "Duplicate"])
        ));
        for i in 0..MAX_CHANNELS {
            assert!(replies.receive(
                1,
                &session,
                &wire("322", &["IrcNick", &format!("#room-{i}"), "1", "other"])
            ));
        }
        assert!(replies.receive(1, &session, &wire("323", &["IrcNick", "end"])));
        let view = replies.view(1).unwrap();
        let DirectoryData::List(list) = &view.data else {
            panic!("expected LIST");
        };
        assert!(matches!(view.status, ReplyStatus::Complete));
        assert_eq!(list.search(&session, "").len(), MAX_CHANNELS);
        assert!(list.truncated);
        assert_eq!(list.search(&session, "TEST{")[0].users, 42);
        assert_eq!(list.search(&session, "RADIO")[0].name, "#Test[");
        assert!(join_line(&session, "#Test[,#else").is_err());
        assert!(join_line(&session, "@#test").is_err());
    }

    #[test]
    fn whois_cards_match_the_nickname_and_drain_abandoned_results() {
        let session = session();
        let mut manager = Manager::default();
        manager.directory.open(1, Some("Rook["));
        manager.directory.sent(&session.nick);
        assert!(
            manager
                .directory
                .can_request(1, &session, Some("rook{"))
                .is_err()
        );
        assert!(
            manager
                .directory
                .can_request(1, &session, Some("Fern"))
                .is_ok()
        );
        manager.directory.open(1, Some("Fern"));
        manager.directory.sent(&session.nick);
        assert!(manager.receive(
            1,
            &session,
            &wire("311", &["IrcNick", "rook{", "u", "h", "*", "Old card"])
        ));
        let mut card = wire(
            "311",
            &["IrcNick", "FERN", "~u", "example.org", "*", "Fern"],
        );
        card.tags.insert("batch".into(), "old".into());
        assert!(!manager.receive(1, &session, &card));
        card.tags.clear();
        assert!(manager.receive(1, &session, &card));
        assert!(manager.receive(
            1,
            &session,
            &wire("330", &["IrcNick", "Fern", "fern_1", "account"])
        ));
        assert!(manager.receive(1, &session, &wire("318", &["IrcNick", "Fern", "end"])));
        let view = manager.directory.view(1).unwrap();
        let DirectoryData::Whois(card) = &view.data else {
            panic!("expected WHOIS");
        };
        assert!(matches!(view.status, ReplyStatus::Complete));
        assert_eq!(card.fields["User and host"], "~u@example.org");
        assert_eq!(card.fields["Account"], "fern_1");
        assert!(whois_line(&session, "Fern,Other").is_err());
        manager.disconnect(1);
        assert!(manager.directory.view(1).is_none());
        assert!(
            manager
                .directory
                .can_request(1, &session, Some("rook{"))
                .is_ok()
        );
    }

    #[test]
    fn moderation_revalidates_the_member_and_advertised_mode() {
        let mut session = session();
        session.buffers[1].users.push("+Fern".into());
        let target = target(1);
        let change = Change::member("kick fern Please slow down").unwrap();
        assert_eq!(
            change.line(&target, &session).unwrap(),
            "KICK #Test[ Fern :Please slow down"
        );
        assert_eq!(
            Change::member("devoice fern")
                .unwrap()
                .line(&target, &session)
                .unwrap(),
            "MODE #Test[ -v Fern"
        );
        assert!(Change::member("kick fern\r\nJOIN #else").is_err());
        session.support.insert("PREFIX".into(), "(o)@".into());
        session.buffers[1].users[0] = "@Fern".into();
        assert!(
            Change::member("voice fern")
                .unwrap()
                .line(&target, &session)
                .is_err()
        );
        session.buffers[1].users.clear();
        assert!(change.line(&target, &session).is_err());
    }
}
