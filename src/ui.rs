use crate::{
    commands, formatting, landscape,
    model::{Kind, Line, Server},
    theme::{self, Theme},
    workspace::{Appearance, Key, Workspace},
};
use gpui_kit::{
    base::{Easing, Transition, transition},
    component::{
        Icon, Sizable,
        input::{Input, InputEvent, InputState},
        label::Label,
        message_scroller::{MessageScroller, MessageScrollerState},
    },
    prelude::FluentBuilder,
    *,
};
use std::{collections::HashMap, time::Duration};

mod about;
mod app_studio;
mod app_window;
mod avatars;
mod catalog;
mod channel;
mod chat_window;
mod chrome;
mod community;
mod contacts;
mod creator_files;
mod creator_storage;
mod desktop;
mod directory;
mod friends;
mod links;
mod navigation;
mod project_source;
mod rooms;
mod simulation_lab;
mod voice;
mod workspace_apps;
use navigation::whois_target;
pub(crate) mod layout;
mod script_studio;
mod sprite_editor;
mod widgets;
mod workspace_manager;
use chrome::{Glyph, Menu};
mod connection;
mod nick_menu;
mod panels;
mod phosphor;
mod pixel_icons;
mod shell;
mod timeline;
mod welcome;

pub(crate) fn bind_room_keys(cx: &mut App) {
    rooms::bind_room_keys(cx);
    welcome::bind_keys(cx);
}

pub mod menu_actions {
    gpui_kit::actions!(
        iarsee,
        [
            About,
            Settings,
            Hide,
            HideOthers,
            ShowAll,
            Quit,
            Connect,
            Join,
            CloseConversation,
            CloseWindow,
            Search,
            Palette,
            ToggleSplit,
            FloatOrDock,
            ToggleMembers,
            Themes,
            Appearance,
            ToggleCompact,
            ToggleFullscreen,
            Minimize,
            Zoom,
            NextConversation,
            PrevConversation,
            CommandHelp,
            Demos,
            Directory,
            Friends,
            Contacts,
            Links,
            Desktop,
            Avatars,
            Shortcuts,
            NextUnread,
            Marketplace,
            ScriptStudio,
            AppStudio,
            Workspaces,
            Pixels,
            Plugins
        ]
    );
}

#[derive(Clone, Copy, PartialEq)]
enum Overlay {
    Welcome,
    Channel,
    Palette,
    Themes,
    Connect,
    Profiles,
    Join,
    Search,
    Settings,
    Appearance,
    Plugins,
    Catalog,
    Peers,
    Rooms,
    Community,
    VoiceLab,
    Directory,
    Friends,
    Studio,
    AppStudio,
    Workspaces,
    Pixels,
    Desktop,
    Avatars,
    Links,
    Shortcuts,
    Unread,
    Demos,
    Review,
    LocalApp,
    About,
}

impl Overlay {
    fn creator(self) -> bool {
        matches!(self, Self::AppStudio | Self::Workspaces | Self::Pixels)
    }
}

#[derive(Clone)]
enum Choice {
    Menu(Menu),
    Open(Overlay),
    Switch(Key),
    Run(String),
    Draft(String),
    Theme(String),
    Close,
    Submit,
    Send,
    Tls,
    SaveProfile,
    Login(&'static str),
    Layout,
    DockApp,
    PopApp,
    PopChat,
    Peer(contacts::Action),
    Room(rooms::Action),
    Directory(directory::Action),
    Friend(friends::Action),
    Studio(script_studio::Action),
    DefinitionFile(bool),
    ExportSpace,
    Desktop(desktop::Action),
    Avatar(avatars::Action),
    Link(links::Action),
    NextUnread,
    Bind(usize, bool),
    ResetKeys,
    Page(bool),
    RefineSearch,
    ReloadApps,
    Widget(String, String),
    LoadProfile(usize),
    ProfilePage(usize),
    ForgetProfile(usize),
    ConfirmForget(usize),
    CancelForget,
    Logs,
    Density,
    Style(Appearance),
    Invoke(String, String),
    StartApp(Box<crate::plugins::Entry>, Option<crate::plugins::Scope>),
    Review(String),
    AppAction(String, String),
    UseDraft(String, String),
    Grant(String),
    RevokeChannels,
    Reel(&'static str),
    Float,
    Dismiss,
}

// The palette and composer share the same local-only argument boundary.
fn app_command(input: &str) -> Option<(&str, &str)> {
    let (command, rest) = input.split_once(char::is_whitespace)?;
    if !command.eq_ignore_ascii_case("/app") {
        return None;
    }
    let rest = rest.trim_start();
    Some(rest.split_once(char::is_whitespace).unwrap_or((rest, "")))
}

fn room_command(command: &str) -> Option<rooms::Action> {
    match command.trim().to_ascii_lowercase().as_str() {
        "/rooms" | "/room" => Some(rooms::Action::Home),
        "/room create" => Some(rooms::Action::Create),
        "/room join" => Some(rooms::Action::Join),
        _ => None,
    }
}

struct Floating {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    drag: Option<(bool, f32, f32)>,
}

pub struct Iarsee {
    ws: Workspace,
    runtime: tokio::runtime::Handle,
    directory: directory::Directory,
    friends: friends::Friends,
    studio: script_studio::Studio,
    app_studio: app_studio::Studio,
    project_source: project_source::Source,
    simulation_lab: simulation_lab::Lab,
    voice_lab: Option<Entity<voice::VoicePanel>>,
    community: community::Manager,
    workspace_apps: workspace_apps::Apps,
    workspace_manager: workspace_manager::Manager,
    sprite_editor: sprite_editor::Editor,
    creator_files: creator_files::Files,
    creator_storage: creator_storage::Storage,
    desktop: desktop::Desktop,
    applied_theme: Option<u64>,
    avatars: avatars::Avatars,
    links: links::Links,
    catalog: catalog::Catalog,
    contacts: contacts::Contacts,
    rooms: rooms::Rooms,
    art_frame: u64,
    art_visible: bool,
    reel: about::Reel,
    layout: layout::Layout,
    docked: Option<String>,
    form_input: Entity<InputState>,
    app_id: String,
    ink: phosphor::Ink,
    scale: f32,
    composer: Entity<InputState>,
    prompt: Entity<InputState>,
    nick: Entity<InputState>,
    channels: Entity<InputState>,
    account: Entity<InputState>,
    password: Entity<InputState>,
    focused_field: Option<EntityId>,
    floating: Option<Floating>,
    tls: bool,
    forget: Option<usize>,
    overlay: Option<Overlay>,
    panel_focus: FocusHandle,
    welcome_focus: FocusHandle,
    dialog_scroll: ScrollHandle,
    menu: Option<Menu>,
    choice: usize,
    drafts: HashMap<Key, String>,
    scrolls: HashMap<Key, Entity<MessageScrollerState>>,
    history: Vec<String>,
    history_pos: usize,
    scratch: String,
    split_ratio: f32,
    resizing: bool,
    titlebar_drag: bool,
    swapped: bool,
    light: Option<bool>,
    theme_list: Vec<Theme>,
}

fn row() -> Div {
    div().flex().flex_row().items_center()
}
fn col() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn dim(c: u32, alpha: u8) -> Rgba {
    rgba(c << 8 | u32::from(alpha))
}
fn dot(c: u32) -> Div {
    div().size(px(5.)).flex_none().bg(rgb(c))
}
fn tag(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(text.into())
}
fn name_color(s: &str, t: &Theme) -> u32 {
    let n = s
        .bytes()
        .fold(17usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize));
    t.nicks[n % t.nicks.len()]
}

impl Iarsee {
    // A companion may be the most recent window to render this entity.
    // WeakEntity::update_in follows that association, which disappears when
    // the companion closes. Use the actual window captured by spawn_in.
    fn update_host(
        weak: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
        update: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> bool {
        let Some(host) = weak.upgrade() else {
            return false;
        };
        cx.update(|window, app| host.update(app, |this, cx| update(this, window, cx)))
            .is_ok()
    }

    fn metric(&self, compact: f32, spacious: f32) -> f32 {
        if self.ws.compact { compact } else { spacious }
    }

    fn sidebar_width(&self) -> f32 {
        self.metric(180., 224.)
    }
    fn member_width(&self) -> f32 {
        self.metric(154., 195.)
    }
    pub fn new(
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer =
            cx.new(|cx| InputState::new(window, cx).placeholder("Write a message or /command"));
        let prompt = cx.new(|cx| InputState::new(window, cx));
        let form_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&form_input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.form_submit(window, cx);
            }
        })
        .detach();
        let nick = cx.new(|cx| InputState::new(window, cx).placeholder("Nickname"));
        let channels = cx.new(|cx| InputState::new(window, cx).placeholder("#channel, #another"));
        let account = cx.new(|cx| InputState::new(window, cx).placeholder("Optional"));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Optional · masked")
        });
        cx.subscribe_in(&composer, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.act(Choice::Send, window, cx);
            }
        })
        .detach();
        for field in [&prompt, &nick, &channels, &account, &password] {
            cx.subscribe_in(field, window, |this, field, ev, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.act(Choice::Submit, window, cx),
                InputEvent::Focus => {
                    this.focused_field = Some(field.entity_id());
                    cx.notify();
                }
                InputEvent::Blur if this.focused_field == Some(field.entity_id()) => {
                    this.focused_field = None;
                    cx.notify();
                }
                InputEvent::Change => {
                    this.choice = 0;
                    // A password entered for one endpoint must never follow an edit
                    // to a different server or login identity.
                    if this.overlay == Some(Overlay::Connect)
                        && [&this.prompt, &this.nick, &this.account]
                            .iter()
                            .any(|input| input.entity_id() == field.entity_id())
                        && !this.password.read(cx).value().is_empty()
                    {
                        this.clear_password(window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            })
            .detach();
        }
        let welcome = !crate::platform::database_path().exists();
        let panel_focus = cx.focus_handle();
        let welcome_focus = cx.focus_handle();
        if welcome {
            window.focus(&welcome_focus, cx);
        } else {
            composer.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.spawn_in(window, async move |weak, cx| {
            let watcher = theme::watch();
            let mut reload_at = None;
            let plugins = crate::plugins::watch_sources();
            let mut rescan_at = None;
            let mut next_art = std::time::Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if !Self::update_host(&weak, cx, |this, window, cx| {
                    let old = this.ws.active;
                    if plugins
                        .as_ref()
                        .is_some_and(|(_, rx)| rx.try_recv().is_ok())
                    {
                        rescan_at = Some(std::time::Instant::now() + Duration::from_millis(400));
                    }
                    if rescan_at.is_some_and(|at| std::time::Instant::now() >= at) {
                        rescan_at = None;
                        this.docked = None;
                        this.ws.alert = this.ws.plugins.command("reload");
                        cx.notify();
                    }
                    if watcher
                        .as_ref()
                        .is_some_and(|(_, rx)| rx.try_recv().is_ok())
                    {
                        reload_at = Some(std::time::Instant::now() + Duration::from_millis(180));
                    }
                    if reload_at.is_some_and(|when| std::time::Instant::now() >= when) {
                        reload_at = None;
                        this.ws.apply_theme(&this.ws.theme.name.clone());
                        if this.overlay == Some(Overlay::Themes) {
                            this.theme_list = theme::names()
                                .iter()
                                .filter_map(|n| theme::load(n).ok())
                                .collect();
                        }
                        cx.notify();
                    }
                    this.ws.focused = window.is_window_active();
                    let now = std::time::Instant::now();
                    if now >= next_art
                        && this.overlay.is_none()
                        && this.ws.results.is_none()
                        && this.ws.focused
                        && this.art_visible
                        && this.ws.appearance.artwork
                        && this.ws.appearance.motion
                        && !cx.reduce_motion()
                        && landscape::artwork_animates(&this.ws.theme)
                    {
                        this.art_frame = this.art_frame.wrapping_add(1);
                        next_art = now + landscape::ART_FRAME_INTERVAL;
                        cx.notify();
                    }
                    if this.ws.tick() {
                        this.switched(old, window, cx);
                        cx.notify();
                    } else if this.animate_about(cx) {
                        cx.notify();
                    }
                    this.poll_contacts(window, cx);
                    this.poll_rooms(window, cx);
                    this.poll_friends(window, cx);
                    if this.applied_theme != Some(this.ws.theme_revision) {
                        this.desktop_restore(cx);
                        this.applied_theme = Some(this.ws.theme_revision);
                    }
                    if std::mem::take(&mut this.ws.flash) {
                        #[cfg(any(target_os = "linux", target_os = "macos"))]
                        crate::automation::notify_desktop();
                        #[cfg(windows)]
                        {
                            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                            if let Ok(handle) = window.window_handle()
                                && let RawWindowHandle::Win32(win) = handle.as_raw()
                            {
                                crate::automation::flash_window(win.hwnd.get());
                            }
                        }
                    }
                    this.layout_tick(window, cx);
                    for (scope, text) in this.ws.plugins.take_replies() {
                        if this.ws.links.get(scope.key.0).is_some_and(|link| {
                            link.endpoint == scope.network
                                && link
                                    .session
                                    .buffers
                                    .get(scope.key.1)
                                    .is_some_and(|b| b.name == scope.channel)
                        }) && let Err(message) = this.ws.send_scoped(scope.key, &text)
                        {
                            this.ws.alert = message;
                        }
                        cx.notify();
                    }
                }) {
                    break;
                }
            }
        })
        .detach();
        Self {
            contacts: contacts::Contacts::new(&runtime, window, cx),
            rooms: rooms::Rooms::new(&runtime, window, cx),
            runtime: runtime.clone(),
            directory: directory::Directory::new(window, cx),
            friends: friends::Friends::new(window, cx),
            studio: script_studio::Studio::new(window, cx),
            app_studio: app_studio::Studio::new(window, cx),
            project_source: project_source::Source::new(window, cx),
            simulation_lab: Default::default(),
            voice_lab: None,
            community: community::Manager::new(None),
            workspace_apps: workspace_apps::Apps::new(window, cx),
            workspace_manager: workspace_manager::Manager::new(),
            sprite_editor: Default::default(),
            creator_files: Default::default(),
            creator_storage: Default::default(),
            desktop: desktop::Desktop::new(window, cx),
            applied_theme: None,
            avatars: avatars::Avatars::new(window, cx),
            links: links::Links::new(window, cx),
            art_frame: 0,
            art_visible: false,
            catalog: catalog::Catalog::new(window, cx),
            ws: Workspace::new(runtime),
            reel: Default::default(),
            layout: Default::default(),
            docked: None,
            form_input,
            app_id: String::new(),
            ink: phosphor::Ink::default(),
            scale: window.scale_factor(),
            composer,
            prompt,
            nick,
            channels,
            account,
            password,
            focused_field: None,
            floating: None,
            tls: true,
            forget: None,
            overlay: welcome.then_some(Overlay::Welcome),
            panel_focus,
            welcome_focus,
            dialog_scroll: ScrollHandle::default(),
            menu: None,
            choice: 0,
            drafts: HashMap::new(),
            scrolls: HashMap::new(),
            history: Vec::new(),
            history_pos: 0,
            scratch: String::new(),
            split_ratio: 0.5,
            resizing: false,
            titlebar_drag: false,
            swapped: false,
            light: None,
            theme_list: Vec::new(),
        }
    }

    fn tap_plain(
        &self,
        id: impl Into<ElementId>,
        action: Choice,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id(id)
            .cursor_pointer()
            .rounded(px(self.ws.theme.radius.min(self.metric(2., 6.))))
            .active({
                let pressed = self.ws.theme.secondary;
                move |s| s.bg(dim(pressed, 64))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)))
    }

    fn tap(&self, id: impl Into<ElementId>, action: Choice, cx: &Context<Self>) -> Stateful<Div> {
        let hover = self.ws.theme.raised;
        self.tap_plain(id, action, cx)
            .hover(move |s| s.bg(rgb(hover)))
    }

    fn button(
        &self,
        id: &'static str,
        g: Glyph,
        action: Choice,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tip = match id {
            "split" if crate::platform::IS_MACOS => "Tile conversations   ⌘\\",
            "find" if crate::platform::IS_MACOS => "Search messages   ⌘F",
            "join" if crate::platform::IS_MACOS => "Join a channel   ⌘T",
            "settings" if crate::platform::IS_MACOS => "Settings   ⌘,",
            "command" if crate::platform::IS_MACOS => "Command palette   ⌘K",
            "split" => "Tile conversations   Ctrl+\\",
            "float" => "Float or dock conversation",
            "detach" => "Open conversation in a new window",
            "find" => "Search messages   Ctrl+F",
            "users" | "hide-members" => "Toggle members",
            "join" => "Join a channel   Ctrl+T",
            "themes" => "Themes",
            "plugins" => "Extensions",
            "settings" => "Settings   Ctrl+,",
            "command" => "Command palette   Ctrl+K",
            _ => id,
        };
        let t = &self.ws.theme;
        let colors = (t.raised, t.border, t.text, t.accent);
        let lit = match id {
            "users" => self.ws.members,
            "float" => self.floating.is_some(),
            "split" => self.ws.other.is_some() && self.floating.is_none(),
            _ => false,
        };
        self.tap(id, action, cx)
            .size(px(self.metric(26., 32.)))
            .justify_center()
            .when(lit, |b| {
                b.bg(dim(t.accent, 22))
                    .border_b_1()
                    .border_color(rgb(t.accent))
            })
            .child(self.icon(
                g,
                self.metric(15., 17.),
                if lit { t.accent } else { t.muted },
            ))
            .tooltip(move |_, cx| cx.new(|_| chrome::Hint(tip, colors)).into())
    }

    fn switched(&mut self, old: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.ws.active == old {
            return;
        }
        if self.ws.other == Some(old) {
            self.swapped = !self.swapped
        }
        if self.ws.other.is_none() {
            self.swapped = false;
        }
        self.drafts
            .insert(old, self.composer.read(cx).value().to_string());
        let draft = self.drafts.remove(&self.ws.active).unwrap_or_default();
        self.composer.update(cx, |s, cx| {
            s.set_value(draft, window, cx);
            if self.overlay.is_none() {
                s.focus(window, cx);
            }
        });
        self.history_pos = self.history.len();
    }

    fn leave_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::AppStudio) {
            self.app_studio.close_suggestions();
            self.app_studio.click_token = std::rc::Rc::new(());
        } else if self.overlay == Some(Overlay::Workspaces) {
            self.workspace_manager.invalidate();
        }
        self.creator_files = Default::default();
        self.creator_storage = Default::default();
        self.dialog_scroll = ScrollHandle::default();
        match self.overlay {
            Some(Overlay::Directory) => self.ws.channel.directory.clear(),
            Some(Overlay::Friends) => self.friends.hide(window, cx),
            Some(Overlay::Peers) => self.contacts.hide(window, cx),
            Some(Overlay::Rooms) => self.rooms.hide(window, cx),
            Some(Overlay::Community) => self.community.invalidate(),
            Some(Overlay::VoiceLab) => self.voice_lab = None,
            Some(Overlay::Connect) => self.clear_password(window, cx),
            Some(Overlay::Links) => self.links.cancel(),
            _ => {}
        }
        self.ws.dismiss_results();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_panel(window, cx);
        self.overlay = None;
        self.composer.update(cx, |s, cx| s.focus(window, cx));
    }

    fn open(&mut self, panel: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        self.open_panel(panel, None, window, cx);
    }

    fn show_whois(&mut self, nick: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = commands::reject_invitation(nick) {
            self.ws.alert = error;
            return;
        }
        self.open_panel(Overlay::Directory, Some(nick), window, cx);
    }

    fn open_panel(
        &mut self,
        panel: Overlay,
        nick: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_panel(window, cx);
        self.forget = None;
        if panel == Overlay::Connect {
            self.tls = true;
            for field in [&self.nick, &self.channels, &self.account] {
                field.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
        self.overlay = Some(panel);
        if panel == Overlay::About {
            self.reel = Default::default();
        }
        if matches!(panel, Overlay::LocalApp | Overlay::Review) {
            self.docked = None;
            self.form_input
                .update(cx, |s, cx| *s = InputState::new(window, cx));
        }
        self.choice = 0;
        if panel == Overlay::Themes {
            self.theme_list = theme::names()
                .iter()
                .filter_map(|n| theme::load(n).ok())
                .collect();
        }
        self.prompt.update(cx, |s, cx| {
            s.set_value(
                match panel {
                    Overlay::Connect => "irc.libera.chat:6697",
                    Overlay::Join => "#",
                    _ => "",
                },
                window,
                cx,
            );
            if matches!(
                panel,
                Overlay::Connect | Overlay::Palette | Overlay::Join | Overlay::Search
            ) {
                s.focus(window, cx);
            } else if panel == Overlay::Welcome {
                window.focus(&self.welcome_focus, cx);
            } else {
                // Keep typing in a dialog from modifying the draft behind it.
                window.focus(&self.panel_focus, cx);
            }
        });
        if panel == Overlay::Channel {
            self.open_channel(window, cx);
        } else if panel == Overlay::Catalog {
            self.open_catalog(window, cx);
        } else if panel == Overlay::Peers {
            self.contacts.open();
        } else if panel == Overlay::Directory {
            self.open_directory(nick, window, cx);
        } else if panel == Overlay::Friends {
            self.open_friends(window, cx);
        } else if panel == Overlay::Studio {
            self.open_studio(window, cx);
        } else if panel == Overlay::Desktop {
            self.open_desktop(window, cx);
        } else if panel == Overlay::Avatars {
            self.open_avatars(window, cx);
        } else if panel == Overlay::Links {
            self.open_links(window, cx);
        }
    }

    fn act(&mut self, action: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some_and(Overlay::creator)
            && matches!(
                action,
                Choice::Run(_) | Choice::NextUnread | Choice::Draft(_) | Choice::Submit
            )
        {
            return;
        }
        let old = self.ws.active;
        let menu = self.menu.take();
        self.ws.alert.clear();
        match action {
            Choice::Menu(m) => {
                self.close(window, cx);
                self.menu = (menu != Some(m)).then_some(m);
                self.choice = 0;
            }
            Choice::Dismiss => {}
            Choice::DefinitionFile(save) => self.pick_definition(save, false, window, cx),
            Choice::ExportSpace => self.pick_definition(true, true, window, cx),
            Choice::Peer(action) => self.peer_action(action, window, cx),
            Choice::Room(action) => {
                if self.overlay != Some(Overlay::Rooms) {
                    if !matches!(
                        action,
                        rooms::Action::Home | rooms::Action::Create | rooms::Action::Join
                    ) {
                        return;
                    }
                    self.open(Overlay::Rooms, window, cx);
                }
                self.room_action(action, window, cx);
            }
            Choice::Directory(action) => self.directory_action(action, window, cx),
            Choice::Friend(action) => self.friend_action(action, window, cx),
            Choice::Studio(action) => self.studio_action(action, window, cx),
            Choice::Desktop(action) => self.desktop_action(action, window, cx),
            Choice::Avatar(action) => self.avatar_action(action, window, cx),
            Choice::Link(action) => self.link_action(action, window, cx),
            Choice::NextUnread => {
                self.close(window, cx);
                self.ws.next_unread();
            }
            Choice::Bind(slot, forward) => self.ws.change_binding(slot, forward),
            Choice::ResetKeys => self.ws.reset_bindings(),
            Choice::Page(older) => {
                self.dialog_scroll = ScrollHandle::default();
                self.ws.search_page(older);
            }
            Choice::RefineSearch => {
                let text = self.ws.search_text().to_owned();
                self.open(Overlay::Search, window, cx);
                self.prompt
                    .update(cx, |s, cx| s.set_value(text, window, cx));
            }
            Choice::PopChat => {
                self.close(window, cx);
                self.pop_chat(window, cx);
            }
            Choice::Reel(control) => self.reel.control(control),
            Choice::Layout => self.toggle_layout(window, cx),
            Choice::Login("save") => self.save_login(window, cx),
            Choice::Login("load") => self.load_login(window, cx),
            Choice::Login(_) => self.forget_login(window, cx),
            Choice::ReloadApps => {
                self.docked = None;
                self.ws.alert = self.ws.plugins.command("reload");
            }
            Choice::DockApp => {
                self.docked = if self.overlay == Some(Overlay::LocalApp) {
                    Some(self.app_id.clone())
                } else {
                    None
                };
                self.close(window, cx);
            }
            Choice::PopApp => {
                self.docked = None;
                self.close(window, cx);
                self.pop_app(cx);
            }
            Choice::Widget(id, input) => {
                if let Err(error) = self.ws.plugins.invoke(&id, &input) {
                    self.ws.alert = error;
                }
            }
            Choice::Review(id) => {
                self.app_id = id;
                self.open(Overlay::Review, window, cx);
            }
            Choice::Grant(command) => {
                if let Err(error) = self.ws.plugins.queue(&command) {
                    self.ws.alert = error.into();
                }
            }
            Choice::RevokeChannels => self.ws.plugins.revoke_all_channels(),
            Choice::StartApp(reviewed, scope) => {
                if !self.ws.plugins.entries().contains(&reviewed) {
                    self.ws.alert = "Package changed. Review its permissions again.".into();
                } else if scope.is_some() && scope != self.ws.app_scope() {
                    self.ws.alert = "Channel changed. Check the app permission again.".into();
                } else if let Err(error) = self.ws.plugins.start_app(&reviewed.id, scope) {
                    self.ws.alert = error;
                } else {
                    self.app_id = reviewed.id;
                    self.open(Overlay::LocalApp, window, cx);
                }
            }
            Choice::AppAction(id, label) => {
                if let Err(error) = self.ws.plugins.action(&id, &label) {
                    self.ws.alert = error;
                }
            }
            Choice::UseDraft(id, text) => {
                let check = self
                    .ws
                    .app_scope()
                    .ok_or_else(|| "Select the granted channel first.".to_string())
                    .and_then(|scope| self.ws.plugins.check_draft(&id, &text, &scope));
                if let Err(error) = check {
                    self.ws.alert = error;
                } else if !self.composer.read(cx).value().is_empty() {
                    self.ws.alert = "Finish your current draft first.".into();
                } else {
                    self.act(Choice::Draft(text), window, cx);
                    return;
                }
            }
            Choice::Invoke(id, input) => {
                if let Err(message) = commands::reject_invitation(&input) {
                    self.ws.alert = message;
                    cx.notify();
                    return;
                }
                if let Err(e) = self.ws.plugins.invoke(&id, &input) {
                    self.ws.alert = e;
                } else if self.overlay != Some(Overlay::LocalApp) || self.app_id != id {
                    self.app_id = id;
                    self.open(Overlay::LocalApp, window, cx);
                }
            }
            Choice::Open(panel) => self.open(panel, window, cx),
            Choice::Close => self.close(window, cx),
            Choice::Switch(key) => {
                self.close(window, cx);
                self.ws.select(key);
            }
            Choice::Run(cmd) => {
                self.close(window, cx);
                if let Some(action) = room_command(&cmd) {
                    self.act(Choice::Room(action), window, cx);
                } else if let Some(page) = contacts::Page::command(&cmd) {
                    self.open(Overlay::Peers, window, cx);
                    self.peer_action(contacts::Action::Page(page), window, cx);
                } else if let Some(nick) = whois_target(&cmd) {
                    self.show_whois(nick, window, cx);
                } else if let Err(err) = self.ws.submit(&cmd) {
                    self.ws.alert = err
                }
            }
            Choice::Draft(cmd) => {
                self.close(window, cx);
                self.composer
                    .update(cx, |s, cx| s.set_value(cmd, window, cx));
            }
            Choice::Logs => self.ws.toggle_logging(),
            Choice::Density => {
                self.ws.toggle_density();
                self.scrolls.clear();
            }
            Choice::Style(prefs) => {
                if prefs.pixel_chat != self.ws.appearance.pixel_chat {
                    self.scrolls.clear();
                }
                self.ws.set_appearance(prefs);
            }
            Choice::SaveProfile => {
                self.ws.alert = match self
                    .connection_profile(cx)
                    .and_then(|p| self.ws.save_profile(p))
                {
                    Ok(()) => {
                        "Profile saved. Use Save login to store a TLS password separately.".into()
                    }
                    Err(error) => error,
                };
            }
            Choice::LoadProfile(i) => self.load_profile(i, window, cx),
            Choice::ProfilePage(i) => {
                self.choice = i;
                self.forget = None;
            }
            Choice::ForgetProfile(i) => self.forget = Some(i),
            Choice::ConfirmForget(i) => {
                if self.forget == Some(i) {
                    self.forget = None;
                    let cleared = self
                        .ws
                        .profiles
                        .get(i)
                        .map_or(Ok(()), crate::credentials::forget);
                    if let Err(error) = cleared.and_then(|_| self.ws.remove_profile(i)) {
                        self.ws.alert = error;
                    }
                    self.choice = self.choice.min(self.ws.profiles.len().saturating_sub(1));
                }
            }
            Choice::CancelForget => self.forget = None,
            Choice::Tls => {
                self.tls = !self.tls;
                self.clear_password(window, cx);
                let address = self.prompt.read(cx).value().to_string();
                let (old, new) = if self.tls {
                    (":6667", ":6697")
                } else {
                    (":6697", ":6667")
                };
                if let Some(host) = address.strip_suffix(old)
                    && (!host.contains(':') || host.ends_with(']'))
                {
                    self.prompt
                        .update(cx, |s, cx| s.set_value(format!("{host}{new}"), window, cx));
                }
            }
            Choice::Float => {
                self.close(window, cx);
                if self.floating.take().is_none() {
                    if self.ws.other.is_none() {
                        self.ws.split();
                        self.swapped = false;
                    }
                    self.floating = Some(Floating {
                        x: 80.,
                        y: 96.,
                        width: 448.,
                        height: 350.,
                        drag: None,
                    });
                }
            }
            Choice::Theme(name) => self.ws.apply_theme(&name),
            Choice::Submit => {
                let text = self.prompt.read(cx).value().trim().to_string();
                match self.overlay {
                    Some(Overlay::Channel) => self.channel_submit(window, cx),
                    Some(Overlay::Connect) => {
                        match self.connection_server(cx) {
                            Ok(server) => self.ws.connect(server),
                            Err(error) => self.ws.alert = error,
                        }
                        if self.ws.alert.is_empty() {
                            self.close(window, cx);
                        }
                    }
                    Some(Overlay::Search) => {
                        self.close(window, cx);
                        self.ws.search(&text);
                    }
                    Some(Overlay::Join) => {
                        let target = if text.starts_with(['#', '&']) {
                            text
                        } else {
                            format!("#{text}")
                        };
                        if target.len() < 2 || target.contains(char::is_whitespace) {
                            self.ws.alert = "Enter a channel name".into();
                        } else {
                            self.close(window, cx);
                            if let Err(e) = self.ws.submit(&format!("/join {target}")) {
                                self.ws.alert = e;
                            }
                        }
                    }
                    Some(Overlay::Palette) => {
                        if let Some((_, action)) = self.choices(cx).get(self.choice).cloned() {
                            self.act(action, window, cx);
                            return;
                        }
                    }
                    _ => {}
                }
            }
            Choice::Send => {
                if self.overlay.is_some() || self.ws.results.is_some() {
                    return;
                }
                let input = self.composer.read(cx).value().trim().to_string();
                if input.is_empty() {
                    return;
                }
                if let Err(message) = commands::reject_invitation(&input) {
                    self.ws.alert = message;
                    self.composer.update(cx, |s, cx| {
                        *s = InputState::new(window, cx).placeholder("Write a message or /command")
                    });
                    self.composer.update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                    return;
                }
                let lower = input.to_ascii_lowercase();
                let panel = match lower.as_str() {
                    "/start" => Some(Overlay::Welcome),
                    "/channel" | "/bans" => Some(Overlay::Channel),
                    "/palette" => Some(Overlay::Palette),
                    "/connect" | "/server" => Some(Overlay::Connect),
                    "/profiles" => Some(Overlay::Profiles),
                    "/theme" => Some(Overlay::Themes),
                    "/search" => Some(Overlay::Search),
                    "/join" | "/j" => Some(Overlay::Join),
                    "/plugin" | "/app" => Some(Overlay::Plugins),
                    "/catalog" => Some(Overlay::Catalog),
                    "/peers" => Some(Overlay::Peers),
                    "/list" => Some(Overlay::Directory),
                    "/studio" => Some(Overlay::Studio),
                    "/appstudio" => Some(Overlay::AppStudio),
                    "/workspaces" => Some(Overlay::Workspaces),
                    "/pixels" => Some(Overlay::Pixels),
                    "/desktop" => Some(Overlay::Desktop),
                    "/avatars" => Some(Overlay::Avatars),
                    "/friends" => Some(Overlay::Friends),
                    "/links" => Some(Overlay::Links),
                    "/keys" => Some(Overlay::Shortcuts),
                    "/unread" => Some(Overlay::Unread),
                    "/demos" => Some(Overlay::Demos),
                    "/settings" => Some(Overlay::Settings),
                    "/about" => Some(Overlay::About),
                    "/appearance" | "/effects" => Some(Overlay::Appearance),
                    _ => None,
                };
                let app = app_command(&input);
                let result = if let Some(action) = room_command(&lower) {
                    self.act(Choice::Room(action), window, cx);
                    Ok(())
                } else if let Some(page) = contacts::Page::command(&lower) {
                    self.open(Overlay::Peers, window, cx);
                    self.peer_action(contacts::Action::Page(page), window, cx);
                    Ok(())
                } else if let Some(nick) = whois_target(&input) {
                    self.show_whois(nick, window, cx);
                    Ok(())
                } else if let Some(id) = lower.strip_prefix("/demos ") {
                    if self.ws.plugins.entries().iter().any(|e| e.id == id.trim()) {
                        self.act(Choice::Review(id.trim().into()), window, cx);
                        Ok(())
                    } else {
                        Err("Unknown app. Use /demos to see installed examples.".into())
                    }
                } else if let Some((id, arg)) = app {
                    self.ws.plugins.invoke(id, arg).map(|_| {
                        self.app_id = id.into();
                        self.open(Overlay::LocalApp, window, cx);
                    })
                } else if lower == "/layout" {
                    self.toggle_layout(window, cx);
                    Ok(())
                } else if lower == "/detach" {
                    self.pop_chat(window, cx);
                    Ok(())
                } else if lower == "/float" {
                    self.act(Choice::Float, window, cx);
                    Ok(())
                } else if let Some(p) = panel {
                    self.open(p, window, cx);
                    Ok(())
                } else if old.1 == 0 && !input.starts_with('/') {
                    Err("Use a command in Status, or join a channel to chat".into())
                } else {
                    self.ws.submit(&input)
                };
                match result {
                    Ok(()) => {
                        if !lower.starts_with('/')
                            && !lower.contains("nickserv")
                            && self.ws.links[old.0]
                                .session
                                .channel_target(&self.ws.buffer(old).name)
                                .is_some()
                        {
                            if self.history.len() >= 200 {
                                self.history.remove(0);
                            }
                            self.history.push(input);
                        }
                        self.history_pos = self.history.len();
                        self.composer.update(cx, |s, cx| {
                            s.set_value("", window, cx);
                            if self.overlay.is_none() {
                                s.focus(window, cx);
                            }
                        });
                    }
                    Err(e) => self.ws.alert = e,
                }
            }
        }
        if self.ws.other.is_none() {
            self.floating = None;
            self.swapped = false;
        }
        self.switched(old, window, cx);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if self.page_dialog(k, cx)
            || self.workspace_file_key(k, window, cx)
            || self.room_key(k, window, cx)
            || self.welcome_key(k, window, cx)
        {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        let key = k.key.as_str();
        let primary = crate::platform::primary_modifier(&k.modifiers);
        if let Some(m) = self.menu
            && !primary
            && !k.modifiers.control
        {
            cx.stop_propagation();
            window.prevent_default();
            let items = m.items();
            match key {
                "up" | "down" => {
                    self.choice =
                        (self.choice + if key == "up" { items.len() - 1 } else { 1 }) % items.len();
                    cx.notify();
                }
                "left" | "right" => self.act(Choice::Menu(m.next(key == "right")), window, cx),
                "enter" => self.act(items[self.choice % items.len()].3.clone(), window, cx),
                _ => self.act(Choice::Close, window, cx),
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if k.modifiers.platform && !k.modifiers.shift && !k.modifiers.alt {
            match (k.modifiers.control, key) {
                (false, "q") => cx.quit(),
                (false, "h") => cx.hide(),
                (false, "w") => window.remove_window(),
                (false, "m") => window.minimize_window(),
                (true, "f") => window.toggle_fullscreen(),
                _ => return self.shortcut(k, primary, window, cx),
            }
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        self.shortcut(k, primary, window, cx)
    }

    fn shortcut(
        &mut self,
        k: &Keystroke,
        primary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = k.key.as_str();
        if self.overlay.is_some_and(Overlay::creator) && key != "escape" {
            // Editable project fields and the pixel grid own their keystrokes.
            return;
        }
        let action = match (primary, key) {
            (_, "f10") => Choice::Menu(Menu::Iarsee),
            (_, "f1") => Choice::Open(Overlay::About),
            (true, "k") => Choice::Open(Overlay::Palette),
            (true, "f") => Choice::Open(Overlay::Search),
            (true, "t") => Choice::Open(Overlay::Join),
            (true, "n") => Choice::Open(Overlay::Connect),
            (true, "s") if self.overlay == Some(Overlay::Connect) => Choice::SaveProfile,
            (true, "\\") => Choice::Run("/split".into()),
            (true, "[") if crate::platform::IS_MACOS && k.modifiers.shift => {
                Choice::Run("/prev".into())
            }
            (true, "]") if crate::platform::IS_MACOS && k.modifiers.shift => {
                Choice::Run("/next".into())
            }
            (_, "tab") if k.modifiers.control => {
                Choice::Run(if k.modifiers.shift { "/prev" } else { "/next" }.into())
            }
            (true, ",") => Choice::Open(Overlay::Settings),
            (_, "escape") if self.overlay == Some(Overlay::Profiles) && self.forget.is_some() => {
                Choice::CancelForget
            }
            (_, "escape") => Choice::Close,
            (_, "up" | "down") if self.overlay == Some(Overlay::Profiles) => {
                let len = self.ws.profiles.len().max(1);
                self.choice = (self.choice + if key == "up" { len - 1 } else { 1 }) % len;
                Choice::CancelForget
            }
            (_, "enter") if self.overlay == Some(Overlay::Profiles) && self.forget.is_none() => {
                if self.ws.profiles.is_empty() {
                    Choice::Open(Overlay::Connect)
                } else {
                    Choice::LoadProfile(self.choice)
                }
            }
            (_, "left") if self.overlay == Some(Overlay::About) => Choice::Reel("changelog"),
            (_, "right") if self.overlay == Some(Overlay::About) => Choice::Reel("credits"),
            (_, "up") if self.overlay == Some(Overlay::About) => Choice::Reel("up"),
            (_, "down") if self.overlay == Some(Overlay::About) => Choice::Reel("down"),
            (_, "enter") if self.overlay == Some(Overlay::About) => Choice::Close,
            (_, "space") if self.overlay == Some(Overlay::About) && self.reel_motion(cx) => {
                Choice::Reel("pause")
            }
            (_, "up" | "down") if self.overlay == Some(Overlay::Palette) => {
                let len = self.choices(cx).len().max(1);
                self.choice = (self.choice + if key == "up" { len - 1 } else { 1 }) % len;
                Choice::Dismiss
            }
            _ if self.overlay.is_some() || self.ws.results.is_some() => return,
            (false, "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9")
                if !k.modifiers.alt
                    && !k.modifiers.shift
                    && !k.modifiers.control
                    && !k.modifiers.platform =>
            {
                let Some(action) = self.bound_key(key) else {
                    return;
                };
                action
            }
            (false, "up" | "down") => {
                if self.history_pos == self.history.len() {
                    self.scratch = self.composer.read(cx).value().to_string();
                }
                self.history_pos = if key == "up" {
                    self.history_pos.saturating_sub(1)
                } else {
                    (self.history_pos + 1).min(self.history.len())
                };
                Choice::Draft(
                    self.history
                        .get(self.history_pos)
                        .unwrap_or(&self.scratch)
                        .clone(),
                )
            }
            (false, "tab") => {
                let val = self.composer.read(cx).value().to_string();
                let (prefix, last) = val
                    .rsplit_once(' ')
                    .map(|(p, l)| (format!("{p} "), l))
                    .unwrap_or((String::new(), &val));
                let complete = if let Some(start) = last.strip_prefix('/') {
                    commands::COMMANDS
                        .iter()
                        .find(|s| s.starts_with(start))
                        .map(|s| format!("/{s} "))
                } else {
                    self.ws
                        .buffer(self.ws.active)
                        .users
                        .iter()
                        .map(|s| s.trim_start_matches(['@', '+', '~', '&', '%']))
                        .find(|s| s.to_lowercase().starts_with(&last.to_lowercase()))
                        .map(|s| format!("{s}{} ", if prefix.is_empty() { ":" } else { "" }))
                };
                let Some(word) = complete else { return };
                Choice::Draft(format!("{prefix}{word}"))
            }
            _ => return,
        };
        cx.stop_propagation();
        window.prevent_default();
        self.act(action, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::app_command;

    #[test]
    fn room_commands_are_local_and_exact() {
        use super::{room_command, rooms::Action};
        assert!(matches!(room_command(" /ROOM join "), Some(Action::Join)));
        assert!(matches!(room_command("/room create"), Some(Action::Create)));
        assert!(matches!(room_command("/rooms"), Some(Action::Home)));
        assert!(room_command("/join #irc").is_none());
        assert!(room_command("/room join extra").is_none());
    }

    #[test]
    fn local_app_arguments_are_preserved() {
        assert_eq!(app_command("/app tally"), Some(("tally", "")));
        assert_eq!(app_command("/APP  tally A"), Some(("tally", "A")));
        assert_eq!(
            app_command("/app notes Café  東京"),
            Some(("notes", "Café  東京"))
        );
        assert_eq!(app_command("/app"), None);
        assert_eq!(app_command("/appearance smooth"), None);
        assert_eq!(app_command("try /app tally A"), None);
    }
}
