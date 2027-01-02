use crate::{
    automation, commands, demo,
    model::{Action, Buffer, Kind, Line, NetCmd, NetEvent, Server, Session},
    network, plugins,
    profiles::{self, Profile},
    storage::{Reply, Store},
    theme::{self, Theme},
};
use std::collections::{HashMap, HashSet};
use tokio::{runtime::Handle, sync::mpsc};

#[cfg(test)]
mod tests;

pub type Key = (usize, usize);

pub const PAGE_SIZE: usize = 25;
const DEFAULT_BINDINGS: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
// Saved function-key bindings use these indices. Append new choices only.
pub const KEY_LABELS: [&str; 18] = [
    "Unassigned",
    "Next unread",
    "Unread inbox",
    "Channel browser",
    "Friends",
    "Script Studio",
    "Conversation links",
    "Plugin marketplace",
    "Desktop & colors",
    "Trusted contacts",
    "New chat window",
    "Recent history",
    "Mentions",
    "Pixel portraits",
    "Type & effects",
    "App Studio",
    "Workspace Manager",
    "Sprite Editor",
];

pub struct Link {
    pub session: Session,
    tx: Option<mpsc::Sender<NetCmd>>,
    rx: mpsc::Receiver<NetEvent>,
    pub endpoint: String,
    pub tls: bool,
    connection_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub pixel_ui: bool,
    pub pixel_chat: bool,
    pub pixel_icons: bool,
    pub glow: bool,
    pub texture: bool,
    pub motion: bool,
    pub artwork: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            pixel_ui: true,
            pixel_chat: true,
            pixel_icons: true,
            glow: true,
            texture: true,
            motion: true,
            artwork: true,
        }
    }
}

pub struct Workspace {
    pub links: Vec<Link>,
    pub active: Key,
    pub other: Option<Key>,
    pub hidden: HashSet<Key>,
    joined: HashSet<Key>,
    pub members: bool,
    pub compact: bool,
    pub appearance: Appearance,
    pub theme: Theme,
    pub aliases: HashMap<String, String>,
    pub profiles: Vec<Profile>,
    pub alert: String,
    pub results: Option<(String, Vec<Line>)>,
    search_query: String,
    pending_search: Option<(String, String, Option<String>)>,
    result_page: usize,
    pub bindings: [u8; 8],
    pub theme_revision: u64,
    pub logging: bool,
    pub plugins: plugins::Host,
    pub automation: automation::Automation,
    pub channel: crate::channel::Manager,
    pub flash: bool,
    pub focused: bool,
    store: Store,
    profile_storage: ProfileStorage,
    automation_storage: ProfileStorage,
    next_connection_id: u64,
    runtime: Handle,
    pub revision: u64,
}

enum ProfileStorage {
    Loading,
    Ready,
    Unavailable,
}

impl Link {
    pub(crate) fn connection_id(&self) -> u64 {
        self.connection_id
    }

    pub fn running(&self) -> bool {
        self.tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }
}

impl Workspace {
    pub fn new(runtime: Handle) -> Self {
        let store = Store::open(crate::platform::database_path());
        Self::with_store(runtime, store)
    }

    fn with_store(runtime: Handle, store: Store) -> Self {
        store.load_or(profiles::PREFERENCE, "[]");
        store.load_or(automation::PREFERENCE, "{}");
        for key in [
            "theme",
            "members",
            "aliases",
            "logging",
            "compact",
            "appearance",
            "bindings",
        ] {
            store.load(key);
        }
        Self {
            links: vec![Link {
                session: demo::session(),
                tx: None,
                rx: mpsc::channel(1).1,
                endpoint: "iarsee Lab".to_string(),
                tls: false,
                connection_id: 0,
            }],
            active: (0, 1),
            other: None,
            hidden: HashSet::new(),
            joined: HashSet::new(),
            members: true,
            compact: true,
            appearance: Appearance::default(),
            theme: Theme::default(),
            aliases: HashMap::new(),
            profiles: Vec::new(),
            alert: String::new(),
            results: None,
            search_query: String::new(),
            pending_search: None,
            result_page: 0,
            bindings: DEFAULT_BINDINGS,
            theme_revision: 0,
            logging: false,
            plugins: plugins::Host::new(),
            automation: automation::Automation::default(),
            channel: crate::channel::Manager::default(),
            flash: false,
            focused: true,
            store,
            profile_storage: ProfileStorage::Loading,
            automation_storage: ProfileStorage::Loading,
            next_connection_id: 1,
            runtime,
            revision: 0,
        }
    }

    pub fn buffer(&self, (n, b): Key) -> &Buffer {
        &self.links[n].session.buffers[b]
    }

    pub fn channel_joined(&self, key: Key) -> bool {
        self.links.get(key.0).is_some_and(|link| {
            link.session.buffers.get(key.1).is_some_and(|buffer| {
                key.1 != 0
                    && link.session.channel_target(&buffer.name) == Some(buffer.name.as_str())
                    && (key.0 == 0 || (link.session.online && self.joined.contains(&key)))
            })
        })
    }

    pub fn select(&mut self, key: Key) {
        if self.active != key {
            self.dismiss_results();
        }
        if self.other == Some(key) {
            self.other = Some(self.active);
        }
        self.active = key;
        self.hidden.remove(&key);
        let b = &mut self.links[key.0].session.buffers[key.1];
        b.unread = 0;
        b.mentions = 0;
        self.revision += 1;
    }

    pub fn keys(&self) -> Vec<Key> {
        self.links
            .iter()
            .enumerate()
            .flat_map(|(n, l)| (0..l.session.buffers.len()).map(move |b| (n, b)))
            .filter(|key| !self.hidden.contains(key))
            .collect()
    }

    fn cycle(&mut self, forward: bool) {
        let keys = self.keys();
        let i = keys.iter().position(|&k| k == self.active).unwrap_or(0);
        let step = if forward { 1 } else { keys.len() - 1 };
        self.select(keys[(i + step) % keys.len()]);
    }

    pub fn unread(&self) -> Vec<Key> {
        let mut keys = self.keys();
        if let Some(i) = keys.iter().position(|key| *key == self.active) {
            keys.rotate_left(i + 1);
        }
        keys.retain(|&key| {
            let b = self.buffer(key);
            b.unread > 0 || b.mentions > 0
        });
        keys.sort_by_key(|&key| self.buffer(key).mentions == 0);
        keys
    }

    pub fn next_unread(&mut self) {
        if let Some(&key) = self.unread().first() {
            self.select(key);
        } else {
            self.alert = "All caught up".into();
        }
    }

    pub fn change_binding(&mut self, slot: usize, forward: bool) {
        let Some(value) = self.bindings.get_mut(slot) else {
            return;
        };
        let count = KEY_LABELS.len() as u8;
        *value = (*value + if forward { 1 } else { count - 1 }) % count;
        self.save_bindings();
    }

    pub fn reset_bindings(&mut self) {
        self.bindings = DEFAULT_BINDINGS;
        self.save_bindings();
    }

    fn save_bindings(&self) {
        self.store.save(
            "bindings",
            &serde_json::to_string(&self.bindings).expect("serialize keys"),
        );
    }

    pub fn split(&mut self) {
        if self.other.take().is_none() {
            self.other = self
                .keys()
                .into_iter()
                .filter(|&k| k != self.active)
                .min_by_key(|&(n, b)| (n != self.active.0, b == 0, b < self.active.1));
        }
    }

    pub fn connect(&mut self, mut server: Server) {
        if server.host.is_empty()
            || server.host.chars().any(char::is_whitespace)
            || server.port == 0
            || server.nick.is_empty()
            || server.nick.chars().any(char::is_whitespace)
        {
            self.alert = "Check server, port and nickname".into();
            return;
        }
        if let Some(ip) = profiles::ipv6_host(&server.host) {
            server.host = ip.to_string();
        }
        let endpoint = profiles::endpoint(&server.host.to_ascii_lowercase(), server.port);
        let previous = self.links.iter().position(|l| l.endpoint == endpoint);
        if let Some(n) = previous
            && self.links[n].running()
        {
            self.select((n, 0));
            self.alert = "That connection is already open".into();
            return;
        }
        let Some(next_id) = self.next_connection_id.checked_add(1) else {
            self.alert = "Connection identity limit reached".into();
            return;
        };
        let connection_id = self.next_connection_id;
        self.next_connection_id = next_id;
        let (tx, commands) = mpsc::channel(128);
        let (events, rx) = mpsc::channel(2048);
        let mut link = Link {
            session: Session::new(&server.host, &server.nick),
            tx: Some(tx),
            rx,
            endpoint,
            tls: server.tls,
            connection_id,
        };
        let n = previous.unwrap_or(self.links.len());
        if previous.is_some() {
            self.automation
                .cancel_connection(self.links[n].connection_id);
            self.channel.disconnect(n);
            self.plugins.revoke(n, None);
            self.joined.retain(|key| key.0 != n);
            link.session.buffers = std::mem::take(&mut self.links[n].session.buffers);
            self.links[n] = link;
        } else {
            self.links.push(link);
        }
        self.runtime.spawn(network::run(server, commands, events));
        self.other = None;
        self.select((n, 0));
    }

    pub fn print(&mut self, text: impl Into<String>, kind: Kind) {
        let (n, b) = self.active;
        let line = Line {
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: text.into(),
            kind,
            nick: "iarsee".into(),
            highlight: false,
        };
        self.links[n].session.push(b, line, Some(b));
    }

    pub fn app_scope(&self) -> Option<plugins::Scope> {
        let (n, b) = self.active;
        let link = &self.links[n];
        let channel = &self.buffer(self.active).name;
        if b == 0
            || (n != 0 && (!link.session.online || !self.joined.contains(&self.active)))
            || link.endpoint.chars().any(plugins::unsafe_display_char)
            || !channel.starts_with(['#', '&'])
            || channel.len() < 2
            || channel
                .chars()
                .any(|c| plugins::unsafe_display_char(c) || c.is_whitespace() || c == ',')
            || link.session.channel_target(channel) != Some(channel.as_str())
        {
            return None;
        }
        Some(plugins::Scope {
            key: self.active,
            network: link.endpoint.clone(),
            channel: channel.clone(),
        })
    }

    fn record(&mut self, n: usize, lines: Vec<(usize, Line)>, app_chat: bool) {
        for (b, line) in lines {
            let link = &self.links[n];
            let target = &link.session.buffers[b].name;
            if link.session.channel_target(target).is_none()
                || !matches!(line.kind, Kind::Chat | Kind::Action)
            {
                continue;
            }
            if self.logging && n != 0 {
                self.store.log(&link.endpoint, target, &line);
            }
            if n == 0 {
                self.plugins.message(&link.endpoint, target, &line);
            }
            if app_chat && (n == 0 || link.session.online) {
                self.plugins
                    .channel_chat((n, b), &link.endpoint, target, &line);
            }
        }
    }

    pub fn tick(&mut self) -> bool {
        let mut dirty = false;
        for n in 1..self.links.len() {
            for _ in 0..128 {
                let Ok(event) = self.links[n].rx.try_recv() else {
                    break;
                };
                if let NetEvent::Message(wire) = &event
                    && self.automation.ignored(wire)
                {
                    continue;
                }
                let active = (self.focused && self.active.0 == n).then_some(self.active.1);
                let link = &mut self.links[n];
                let session = &mut link.session;
                // Batch playback is display-only. Keep it out of the live event
                // path, including roster changes, hidden buffers and the logger.
                if matches!(&event, NetEvent::Message(wire) if wire.command == "BATCH" || wire.tags.contains_key("batch"))
                {
                    dirty |= !session.receive_highlights(event, active, &[]).is_empty();
                    continue;
                }
                let live_chat =
                    matches!(&event, NetEvent::Message(wire) if session.live_chat(wire));
                let app_chat = match &event {
                    NetEvent::Message(wire) => {
                        if self.channel.receive(n, session, wire) {
                            dirty = true;
                            continue;
                        }
                        if let Some(b) = session.departed_channel(wire) {
                            self.automation
                                .cancel_channel(link.connection_id, &session.buffers[b].name);
                            self.joined.remove(&(n, b));
                            self.plugins.revoke(n, Some(b));
                        } else if let Some((b, kind)) = session.app_activity(wire) {
                            self.plugins.channel_activity(
                                (n, b),
                                &link.endpoint,
                                &session.buffers[b].name,
                                kind,
                            );
                        }
                        session.app_chat(wire)
                    }
                    NetEvent::Offline => {
                        self.automation.cancel_connection(link.connection_id);
                        self.channel.disconnect(n);
                        self.plugins.revoke(n, None);
                        self.joined.retain(|key| key.0 != n);
                        false
                    }
                    _ => false,
                };
                let join = match &event {
                    NetEvent::Message(m)
                        if session.online
                            && !m.tags.contains_key("batch")
                            && session.is_own_join(m) =>
                    {
                        m.params.first().cloned()
                    }
                    _ => None,
                };
                let added =
                    session.receive_highlights(event, active, &self.automation.config.highlights);
                if live_chat
                    && self.automation.config.flash
                    && added
                        .iter()
                        .any(|(b, line)| line.highlight && active != Some(*b))
                {
                    self.flash = true;
                }
                if let Some(channel) = join {
                    let key = (n, session.ensure(&channel));
                    self.joined.insert(key);
                    self.hidden.remove(&key);
                    if self.active == (n, 0) {
                        self.select(key);
                    }
                }
                for (b, _) in &added {
                    if *b != 0 {
                        self.hidden.remove(&(n, *b));
                    }
                }
                if live_chat && app_chat && self.links[n].session.online {
                    for (b, line) in &added {
                        if self.joined.contains(&(n, *b))
                            && matches!(line.kind, Kind::Chat | Kind::Action)
                        {
                            let channel = self.links[n].session.buffers[*b].name.clone();
                            let notices = self.automation.channel_message(
                                self.links[n].connection_id,
                                &channel,
                                &line.text,
                            );
                            for text in notices {
                                self.links[n].session.push(
                                    *b,
                                    Line {
                                        time: chrono::Local::now().format("%H:%M").to_string(),
                                        text,
                                        kind: Kind::Notice,
                                        nick: "iarsee".into(),
                                        highlight: false,
                                    },
                                    Some(*b),
                                );
                            }
                        }
                    }
                }
                self.record(n, added, app_chat);
                dirty = true;
            }
        }
        if let Some(due) = self.automation.tick(std::time::Instant::now()) {
            if let Some(n) = self
                .links
                .iter()
                .position(|link| link.connection_id == due.connection)
                && let Some(b) = self.links[n].session.find(&due.channel)
            {
                let _ = self.send_scoped((n, b), &due.text);
            }
            dirty = true;
        }
        for result in self.store.drain() {
            dirty = true;
            match result {
                Reply::Preference(key, value) => match key.as_str() {
                    "theme" => {
                        if let Ok(t) = theme::load(&value) {
                            self.theme = t;
                            self.theme_revision += 1;
                        }
                    }
                    "members" => self.members = value == "true",
                    "compact" => self.compact = value == "true",
                    "bindings" => {
                        if let Ok(keys) = serde_json::from_str::<[u8; 8]>(&value)
                            && keys.iter().all(|&v| (v as usize) < KEY_LABELS.len())
                        {
                            self.bindings = keys;
                        }
                    }
                    "appearance" => {
                        self.appearance = serde_json::from_str(&value).unwrap_or_default()
                    }
                    "aliases" => self.aliases = serde_json::from_str(&value).unwrap_or_default(),
                    "logging" => self.logging = value == "true",
                    automation::PREFERENCE
                        if matches!(self.automation_storage, ProfileStorage::Loading) =>
                    {
                        match self.automation.load(&value) {
                            Ok(()) => self.automation_storage = ProfileStorage::Ready,
                            Err(error) => {
                                self.automation_storage = ProfileStorage::Unavailable;
                                self.alert = error;
                            }
                        }
                    }
                    profiles::PREFERENCE
                        if matches!(self.profile_storage, ProfileStorage::Loading) =>
                    {
                        self.profile_storage = ProfileStorage::Ready;
                        match profiles::decode(&value) {
                            Ok(saved) => self.profiles = saved,
                            Err(error) => self.alert = error,
                        }
                    }
                    _ => {}
                },
                Reply::Lines {
                    network,
                    buffer,
                    query,
                    lines,
                } => {
                    if !self
                        .pending_search
                        .as_ref()
                        .is_some_and(|(n, b, q)| n == &network && b == &buffer && q == &query)
                    {
                        continue;
                    }
                    self.pending_search = None;
                    let title = format!(
                        "{} · {} · {}",
                        network,
                        buffer,
                        query.as_deref().unwrap_or("History")
                    );
                    self.results = Some((title, lines.into_iter().map(|(_, line)| line).collect()));
                }
                Reply::Error(error) => {
                    if matches!(self.profile_storage, ProfileStorage::Loading) {
                        self.profile_storage = ProfileStorage::Unavailable;
                    }
                    if matches!(self.automation_storage, ProfileStorage::Loading) {
                        self.automation_storage = ProfileStorage::Unavailable;
                    }
                    self.alert = error;
                }
            }
        }
        dirty |= self.plugins.changed();
        for msg in self.plugins.drain() {
            self.alert = msg;
            dirty = true;
        }
        dirty
    }

    pub fn save_profile(&mut self, profile: Profile) -> Result<(), String> {
        let profile = profile.normalized()?;
        let mut saved = self.profiles.clone();
        if let Some(previous) = saved.iter_mut().find(|entry| entry.same_identity(&profile)) {
            *previous = profile;
        } else if saved.len() < profiles::MAX_PROFILES {
            saved.push(profile);
        } else {
            return Err(format!(
                "Save at most {} server profiles",
                profiles::MAX_PROFILES
            ));
        }
        self.persist_profiles(saved)
    }

    pub fn remove_profile(&mut self, index: usize) -> Result<(), String> {
        if index >= self.profiles.len() {
            return Err("That saved server profile does not exist".into());
        }
        let mut saved = self.profiles.clone();
        saved.remove(index);
        self.persist_profiles(saved)
    }

    fn persist_profiles(&mut self, saved: Vec<Profile>) -> Result<(), String> {
        match self.profile_storage {
            ProfileStorage::Loading => return Err("Saved server profiles are still loading".into()),
            ProfileStorage::Unavailable => {
                return Err("Saved server profiles are unavailable".into());
            }
            ProfileStorage::Ready => {}
        }
        let value = serde_json::to_string(&saved)
            .map_err(|_| "Could not encode saved server profiles".to_string())?;
        self.store.save(profiles::PREFERENCE, &value);
        self.profiles = saved;
        self.revision += 1;
        Ok(())
    }

    pub fn apply_theme(&mut self, name: &str) {
        match theme::load(name) {
            Ok(t) => {
                self.store.save("theme", &t.name);
                self.theme = t;
                self.theme_revision += 1;
                self.revision += 1;
            }
            Err(err) => self.alert = err,
        }
    }

    pub fn submit(&mut self, input: &str) -> Result<(), String> {
        let target = &self.buffer(self.active).name;
        let nick = &self.links[self.active.0].session.nick;
        let actions = commands::parse(input, target, nick, &self.aliases)?;
        for action in actions {
            let (n, b) = self.active;
            match action {
                Action::Connect {
                    host,
                    port,
                    tls,
                    nick,
                } => self.connect(Server {
                    host,
                    port,
                    tls,
                    nick,
                    ..Default::default()
                }),
                Action::Disconnect => {
                    self.automation
                        .cancel_connection(self.links[n].connection_id);
                    self.channel.disconnect(n);
                    self.plugins.revoke(n, None);
                    self.joined.retain(|key| key.0 != n);
                    if let Some(tx) = self.links[n].tx.take() {
                        let _ = tx.try_send(NetCmd::Quit);
                    }
                    self.links[n].session.online = false;
                }
                Action::Send(raw) => self.send(raw)?,
                Action::Query(name) => {
                    let index = self.links[n].session.ensure(&name);
                    self.select((n, index));
                }
                Action::Print(text) => self.print(text, Kind::Notice),
                Action::Local(name, args) => match name.as_str() {
                    "highlight" | "ignore" | "notify" | "popup" | "timer" | "script" => {
                        if matches!(name.as_str(), "highlight" | "ignore" | "notify" | "popup")
                            && !matches!(self.automation_storage, ProfileStorage::Ready)
                        {
                            return Err("Automation preferences are loading or unavailable".into());
                        }
                        if name == "timer"
                            && args.split_whitespace().next() == Some("add")
                            && (n == 0
                                || !self.links[n].session.online
                                || !self.joined.contains(&(n, b)))
                        {
                            return Err(
                                "Timers require a joined channel on an online connection".into()
                            );
                        }
                        if name == "script"
                            && args.split_whitespace().next() == Some("on")
                            && !self.channel_joined((n, b))
                        {
                            return Err(
                                "Script handlers require a joined channel or a Lab channel".into(),
                            );
                        }
                        if name == "script" && args.split_whitespace().next() == Some("test") {
                            if n != 0 || !self.channel_joined((n, b)) {
                                return Err(
                                    "Script tests are available only in a Lab channel".into()
                                );
                            }
                            let text = args.trim().strip_prefix("test").unwrap().trim();
                            if text.is_empty()
                                || text.len() > 300
                                || text.chars().any(char::is_control)
                            {
                                return Err(
                                    "Usage: /script test <synthetic message> (maximum 300 bytes)"
                                        .into(),
                                );
                            }
                            let channel = self.buffer((n, b)).name.clone();
                            let notices = self.automation.channel_message(0, &channel, text);
                            if notices.is_empty() {
                                self.print("Script test: no local output", Kind::Notice);
                            } else {
                                for notice in notices {
                                    self.print(notice, Kind::Notice);
                                }
                            }
                            self.revision += 1;
                            continue;
                        }
                        let channel = self.buffer((n, b)).name.clone();
                        let id = self.links[n].connection_id;
                        let (message, save) =
                            self.automation.command(&name, &args, id, &channel)?;
                        if save {
                            self.store
                                .save(automation::PREFERENCE, &self.automation.save()?);
                        }
                        self.print(message, Kind::Notice);
                        self.revision += 1;
                    }
                    "demo" => self.select((0, 1)),
                    "next" | "prev" => self.cycle(name == "next"),
                    "nextunread" => self.next_unread(),
                    "mentions" => self.search("is:mention"),
                    "users" => {
                        self.members = !self.members;
                        self.store.save("members", &self.members.to_string());
                    }
                    "split" => self.split(),
                    "clear" => self.links[n].session.buffers[b].lines.clear(),
                    "close" if b != 0 => {
                        self.automation.cancel_channel(
                            self.links[n].connection_id,
                            &self.links[n].session.buffers[b].name,
                        );
                        self.plugins.revoke(n, Some(b));
                        self.hidden.insert((n, b));
                        let next = self.other.take().unwrap_or((n, 0));
                        self.select(next);
                    }
                    "alias" | "unalias" => {
                        let mut parts = args.splitn(2, char::is_whitespace);
                        let key = parts
                            .next()
                            .unwrap_or_default()
                            .trim_start_matches('/')
                            .to_lowercase();
                        if key.is_empty() {
                            self.print(format!("Aliases: {:?}", self.aliases), Kind::Notice);
                        } else if name == "unalias" {
                            self.aliases.remove(&key);
                        } else {
                            let body = parts.next().ok_or("Usage: /alias name command")?;
                            self.aliases.insert(key, body.trim().to_string());
                        }
                        self.store.save(
                            "aliases",
                            &serde_json::to_string(&self.aliases).map_err(|e| e.to_string())?,
                        );
                    }
                    "theme" if args.is_empty() => {
                        self.print(theme::names().join(" · "), Kind::Notice)
                    }
                    "theme" => self.apply_theme(&args),
                    "reload" => self.apply_theme(&self.theme.name.clone()),
                    "plugin" => {
                        let msg = self.plugins.command(&args);
                        self.print(msg, Kind::Notice);
                    }
                    "search" | "history" => self.search(&args),
                    _ => return Err(format!("Unavailable here: /{name}")),
                },
            }
        }
        Ok(())
    }

    pub fn search(&mut self, text: &str) {
        self.dismiss_results();
        let text = text.trim();
        if text.len() > 512 || text.chars().any(char::is_control) {
            self.alert = "Enter a single search line up to 512 bytes.".into();
            return;
        }
        self.search_query = text.to_owned();
        let link = &self.links[self.active.0];
        let buf = self.buffer(self.active);
        if self.active.0 == 0 || !self.logging || link.session.channel_target(&buf.name).is_none() {
            let filter = crate::storage::SearchFilter::parse(text);
            let mut found = buf
                .lines
                .iter()
                .rev()
                .filter(|line| filter.matches(line))
                .take(200)
                .cloned()
                .collect::<Vec<_>>();
            found.reverse();
            self.results = Some((format!("{} · {}", buf.name, text), found));
        } else {
            if text.is_empty() {
                self.store.history(&link.endpoint, &buf.name, None, 200);
            } else {
                self.store.search(&link.endpoint, &buf.name, text);
            }
            self.pending_search = Some((
                link.endpoint.clone(),
                buf.name.clone(),
                (!text.is_empty()).then(|| text.to_owned()),
            ));
        }
    }

    pub fn dismiss_results(&mut self) {
        self.results = None;
        self.pending_search = None;
        self.result_page = 0;
        self.search_query.clear();
    }

    pub fn search_text(&self) -> &str {
        &self.search_query
    }
    pub fn result_page(&self) -> usize {
        self.result_page
    }

    pub fn search_page(&mut self, older: bool) {
        if let Some((_, lines)) = &self.results {
            self.result_page = if older {
                (self.result_page + 1).min(lines.len().saturating_sub(1) / PAGE_SIZE)
            } else {
                self.result_page.saturating_sub(1)
            };
        }
    }

    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
        self.store.save(
            "appearance",
            &serde_json::to_string(&appearance).expect("serialize display switches"),
        );
    }

    pub fn toggle_density(&mut self) {
        self.compact = !self.compact;
        self.store.save("compact", &self.compact.to_string());
    }

    pub fn toggle_logging(&mut self) {
        self.logging = !self.logging;
        self.store.save("logging", &self.logging.to_string());
    }

    pub(crate) fn send(&mut self, raw: String) -> Result<(), String> {
        self.send_from(self.active, raw)
    }

    /// Detached composers can address only their own conversation. Preserve
    /// normal echo, opt-in logging and plugin events without selecting a tab.
    pub(crate) fn send_chat_message(&mut self, key: Key, text: &str) -> Result<(), String> {
        let (n, b) = key;
        let link = self.links.get(n).ok_or("Connection closed")?;
        let target = &link
            .session
            .buffers
            .get(b)
            .ok_or("Conversation closed")?
            .name;
        if b == 0
            || self.hidden.contains(&key)
            || link.session.find(target) != Some(b)
            || target
                .chars()
                .any(|c| c == ',' || c.is_whitespace() || plugins::unsafe_display_char(c))
        {
            return Err("Conversation unavailable".into());
        }
        if let Some(channel) = link.session.channel_target(target)
            && (channel != target || (n != 0 && !self.joined.contains(&key)))
        {
            return Err("Channel is no longer joined".into());
        }
        if text.chars().any(char::is_control) {
            return Err("Message contains control characters.".into());
        }
        if text.trim_start().starts_with('/') && !text.starts_with("/me ") {
            return Err("Use the main window for commands, or /me for an action.".into());
        }
        let actions = commands::parse(text, target, &link.session.nick, &HashMap::new())?;
        match actions.as_slice() {
            [Action::Send(line)] => self.send_from(key, line.clone()),
            _ => Err("Use one message of at most 510 IRC bytes.".into()),
        }
    }

    fn send_from(&mut self, (n, b): Key, raw: String) -> Result<(), String> {
        commands::reject_invitation(&raw)?;
        let wire = network::parse(&raw).ok_or("Invalid IRC message")?;
        let link = &mut self.links[n];
        if n == 0 {
            match wire.command.as_str() {
                "JOIN" => {
                    let name = wire.params.first().ok_or("Channel required")?;
                    let idx = link.session.ensure(name);
                    self.select((n, idx));
                    return Ok(());
                }
                "NICK" => {
                    link.session.nick = wire.params.first().ok_or("Nickname required")?.clone();
                    return Ok(());
                }
                "PRIVMSG" | "NOTICE" => {}
                _ => return Err("Offline preview · use /server to connect".into()),
            }
        } else {
            if !link.session.online {
                return Err("Wait for registration or reconnect".into());
            }
            link.tx
                .as_ref()
                .ok_or("Disconnected")?
                .try_send(NetCmd::Send(raw))
                .map_err(|_| "Unable to queue command; try again")?;
        }
        let app_chat = link.session.app_chat(&wire);
        if wire.command == "PART" {
            for channel in wire
                .params
                .first()
                .into_iter()
                .flat_map(|names| names.split(','))
                .filter_map(|name| link.session.find(name))
            {
                self.automation
                    .cancel_channel(link.connection_id, &link.session.buffers[channel].name);
                self.plugins.revoke(n, Some(channel));
                self.joined.remove(&(n, channel));
            }
        } else if wire.command == "QUIT" {
            self.automation.cancel_connection(link.connection_id);
            self.plugins.revoke(n, None);
            self.joined.retain(|key| key.0 != n);
            self.channel.disconnect(n);
        }
        let added = link.session.echo(wire, Some(b));
        self.record(n, added, app_chat);
        Ok(())
    }

    /// Send a single plain channel message without changing selection or invoking apps.
    pub(crate) fn send_scoped(&mut self, key: Key, text: &str) -> Result<(), String> {
        commands::reject_invitation(text)?;
        let (n, b) = key;
        let link = self.links.get(n).ok_or("Connection no longer exists")?;
        let buffer = link
            .session
            .buffers
            .get(b)
            .ok_or("Channel no longer exists")?;
        let target = &buffer.name;
        if b == 0
            || target.len() < 2
            || link.session.channel_target(target) != Some(target.as_str())
            || target
                .chars()
                .any(|c| c.is_whitespace() || plugins::unsafe_display_char(c) || c == ',')
        {
            return Err("A valid channel is required".into());
        }
        if n != 0 && (!link.session.online || !self.joined.contains(&key)) {
            return Err("Channel is no longer joined".into());
        }
        if text.is_empty() || text.chars().any(char::is_control) {
            return Err("Message contains invalid characters".into());
        }
        let raw = format!("PRIVMSG {target} :{text}");
        if raw.len() > 510 {
            return Err("IRC message exceeds 510 bytes".into());
        }
        let wire = network::parse(&raw).ok_or("Invalid IRC message")?;
        let link = &mut self.links[n];
        if n != 0 {
            link.tx
                .as_ref()
                .ok_or("Disconnected")?
                .try_send(NetCmd::Send(raw))
                .map_err(|_| "Unable to queue message; try again")?;
        }
        let added = link.session.echo(wire, Some(b));
        // Skip Lab's message counter and never feed automated replies back to apps.
        if n != 0 {
            self.record(n, added, false);
        }
        self.revision += 1;
        Ok(())
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        for link in &self.links {
            if let Some(tx) = &link.tx {
                let _ = tx.try_send(NetCmd::Quit);
            }
        }
    }
}
