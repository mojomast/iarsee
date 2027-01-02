use super::*;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

impl Iarsee {
    pub(super) fn choices(&self, cx: &Context<Self>) -> Vec<(String, Choice)> {
        let value = self.prompt.read(cx).value();
        let query = value.trim().to_lowercase();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        };
        let buffers = self.ws.keys().into_iter().filter_map(|key| {
            let name = &self.ws.buffer(key).name;
            let network = &self.ws.links[key.0].session.name;
            matches(&format!("{name} {network}")).then(|| (name.clone(), Choice::Switch(key)))
        });
        let entry_points = [
            (
                "Create room",
                "/room create host invite private LAN",
                Choice::Room(rooms::Action::Create),
            ),
            (
                "Join room",
                "/room join invitation private LAN",
                Choice::Room(rooms::Action::Join),
            ),
            (
                "LAN rooms",
                "/rooms native private chat saved restore device identity recover draft outbox messages workspace return",
                Choice::Room(rooms::Action::Home),
            ),
            (
                "Connect to IRC",
                "/connect /server network",
                Choice::Open(Overlay::Connect),
            ),
            (
                "Explore the Lab",
                "/demo offline iarsee lab",
                Choice::Run("/demo".into()),
            ),
        ]
        .into_iter()
        .filter(|(title, keywords, _)| matches(&format!("{title} {keywords}")))
        .map(|(title, _, choice)| (title.into(), choice));
        let tools = [
            (
                "Getting started",
                "/start welcome onboarding",
                Overlay::Welcome,
            ),
            (
                "Channel manager",
                "/channel /bans topic modes",
                Overlay::Channel,
            ),
            ("Saved profiles", "/profiles networks", Overlay::Profiles),
            ("Join a channel", "/join /j", Overlay::Join),
            ("Channel browser", "/list directory", Overlay::Directory),
            ("Script Studio", "/studio debugger editor", Overlay::Studio),
            (
                "App Studio",
                "/appstudio local remix poll builder",
                Overlay::AppStudio,
            ),
            (
                "Workspace Manager",
                "/workspaces template friends creative",
                Overlay::Workspaces,
            ),
            ("Sprite Editor", "/pixels draw pixel art", Overlay::Pixels),
            ("Friends", "/friends presence", Overlay::Friends),
            (
                "Desktop & colors",
                "/desktop widgets theme editor",
                Overlay::Desktop,
            ),
            ("Pixel portraits", "/avatars nick", Overlay::Avatars),
            ("Conversation links", "/links previews", Overlay::Links),
            ("Keyboard shortcuts", "/keys bindings", Overlay::Shortcuts),
            ("Unread inbox", "/unread mentions", Overlay::Unread),
            ("Search messages", "/search /find", Overlay::Search),
            ("Change theme", "/theme appearance", Overlay::Themes),
            (
                "Type & effects",
                "/effects /appearance pixel lighting",
                Overlay::Appearance,
            ),
            ("Settings", "/settings preferences", Overlay::Settings),
            ("App demos", "/demos examples showcase", Overlay::Demos),
            (
                "Synthetic voice lab",
                "simulation audio playback",
                Overlay::VoiceLab,
            ),
            (
                "Community directory",
                "private channels",
                Overlay::Community,
            ),
            (
                "Plugin marketplace",
                "/catalog browser signed install updates",
                Overlay::Catalog,
            ),
            (
                "Trusted contacts",
                "/peers encrypted Tailcat pairing",
                Overlay::Peers,
            ),
            (
                "Manage plugins",
                "/plugin /app extensions",
                Overlay::Plugins,
            ),
            (
                "About iarsee",
                "/about Renaissance version credits changelog",
                Overlay::About,
            ),
        ]
        .into_iter()
        .filter(|(title, keywords, _)| matches(&format!("{title} {keywords}")))
        .map(|(title, _, overlay)| (title.into(), Choice::Open(overlay)));
        let actions = [
            ("Look up a nickname", "/whois"),
            ("Paired apps and games", "/peerapps"),
            ("File transfers", "/transfers"),
            ("Toggle split view", "/split"),
            ("Toggle member list", "/users"),
            ("Show recent history", "/history"),
            ("Next unread conversation", "/nextunread"),
            ("Search mentions", "/mentions"),
            ("Next buffer", "/next"),
            ("Previous buffer", "/prev"),
            ("Show IRC help", "/help"),
            ("Reload theme", "/reload"),
            ("Disconnect", "/disconnect"),
            ("Close buffer", "/close"),
        ]
        .into_iter()
        .filter(|(title, command)| matches(&format!("{title} {command}")))
        .map(|(title, command)| (title.into(), Choice::Run(command.into())));

        let apps = self
            .ws
            .plugins
            .entries()
            .into_iter()
            .filter(|entry| entry.enabled && entry.command)
            .filter(|e| matches(&format!("{} /app {}", e.title, e.id)))
            .map(|e| {
                (
                    format!("{}  /app {}", e.title, e.id),
                    Choice::Invoke(e.id, String::new()),
                )
            });
        if query.is_empty() {
            return buffers
                .take(3)
                .chain(apps.take(2))
                .chain(entry_points.take(2))
                .chain(tools)
                .take(8)
                .collect();
        }

        let slash = value.trim().strip_prefix('/');
        let exact = slash.and_then(|text| {
            if let Some((id, arg)) = app_command(value.trim()) {
                return Some((
                    value.trim().to_owned(),
                    Choice::Invoke(id.into(), arg.into()),
                ));
            }
            if let Some(id) = query.strip_prefix("/demos ") {
                return Some((query.clone(), Choice::Review(id.trim().into())));
            }
            let (command, _) = text.split_once(char::is_whitespace)?;
            commands::COMMANDS
                .contains(&command.to_ascii_lowercase().as_str())
                .then(|| {
                    let command = value.trim().to_owned();
                    (command.clone(), Choice::Run(command))
                })
        });
        let float = matches("Float or dock conversation /float")
            .then(|| ("Float or dock conversation".into(), Choice::Float));
        let detach = matches("Open conversation in a new window /detach")
            .then(|| ("Open conversation in a new window".into(), Choice::PopChat));
        let drafts = commands::COMMANDS
            .iter()
            .filter(|command| {
                ![
                    "connect",
                    "profiles",
                    "server",
                    "join",
                    "j",
                    "search",
                    "about",
                    "effects",
                    "settings",
                    "float",
                    "detach",
                    "catalog",
                    "studio",
                    "desktop",
                    "avatars",
                    "friends",
                    "list",
                    "links",
                    "keys",
                    "unread",
                    "nextunread",
                    "mentions",
                    "peers",
                    "peerapps",
                    "transfers",
                    "app",
                    "theme",
                    "plugin",
                    "palette",
                    "split",
                    "users",
                    "history",
                    "whois",
                    "next",
                    "prev",
                    "demo",
                    "demos",
                    "help",
                    "reload",
                    "disconnect",
                    "close",
                ]
                .contains(command)
            })
            .filter_map(|command| {
                let title = format!("/{command}");
                matches(&title).then(|| (title.clone(), Choice::Draft(format!("{title} "))))
            });

        exact
            .into_iter()
            .chain(entry_points)
            .chain(apps)
            .chain(self.ws.profiles.iter().enumerate().filter_map(|(i, p)| {
                let label = format!("{} · {}", p.address(), p.nick);
                matches(&label).then_some((label, Choice::LoadProfile(i)))
            }))
            .chain(buffers)
            .chain(tools)
            .chain(actions)
            .chain(float)
            .chain(detach)
            .chain(drafts)
            .take(8)
            .collect()
    }

    pub(super) fn page_dialog(&self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some()
            || (self.ws.results.is_none() && matches!(self.overlay, None | Some(Overlay::About)))
            || key.modifiers.platform
            || key.modifiers.control
            || key.modifiers.shift
            || key.modifiers.alt
        {
            return false;
        }
        let direction = match key.key.as_str() {
            "pageup" => 1.,
            "pagedown" => -1.,
            _ => return false,
        };
        let handle = &self.dialog_scroll;
        let end = handle.max_offset().y;
        if end <= px(0.) {
            return false;
        }
        let step = (handle.bounds().size.height - px(36.)).max(px(32.));
        let y = (handle.offset().y + step * direction).clamp(-end, px(0.));
        handle.set_offset(point(px(0.), y));
        cx.notify();
        true
    }

    pub(super) fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let height = window.viewport_size().height;
        let available = (height - px(self.metric(34., 39.) + 24.)).min(px(720.));
        let (mark, title, subtitle, content, footer) =
            if let Some((scope, lines)) = &self.ws.results {
                (
                    Glyph::Search,
                    "Search results",
                    scope.trim_end_matches(" · ").to_owned(),
                    self.result_rows(&lines[self.result_range(lines.len())])
                        .into_any_element(),
                    self.search_footer(lines.len(), cx).into_any_element(),
                )
            } else {
                let Some(panel) = self.overlay else {
                    return div().into_any_element();
                };
                self.panel_content(panel, window, cx)
            };

        let t = &self.ws.theme;
        col()
            .w(px(
                if matches!(
                    self.overlay,
                    Some(
                        Overlay::Studio
                            | Overlay::Directory
                            | Overlay::Desktop
                            | Overlay::Avatars
                            | Overlay::AppStudio
                            | Overlay::Workspaces
                            | Overlay::Pixels
                    )
                ) {
                    670.
                } else if self.ws.results.is_some()
                    || matches!(
                        self.overlay,
                        Some(
                            Overlay::Peers
                                | Overlay::Catalog
                                | Overlay::Friends
                                | Overlay::Links
                                | Overlay::Unread
                                | Overlay::Shortcuts
                                | Overlay::Rooms
                                | Overlay::Welcome
                        )
                    )
                {
                    586.
                } else {
                    self.metric(428., 480.)
                },
            ))
            .max_w_full()
            .max_h(available)
            .overflow_hidden()
            .rounded(px(t.radius.min(self.metric(3., 8.))))
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.surface))
            .text_color(rgb(t.text))
            .shadow_lg()
            .child(
                row()
                    .h(px(2.))
                    .flex_none()
                    .child(div().w(px(48.)).h_full().bg(rgb(t.accent)))
                    .child(div().w(px(13.)).h_full().bg(rgb(t.secondary)))
                    .child(div().flex_1().h_full().bg(rgb(t.raised))),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(self.metric(9., 12.)))
                    .px(px(self.metric(12., 16.)))
                    .py(px(self.metric(7., 12.)))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(self.panel_mark(mark, self.metric(26., 34.), true))
                    .child(
                        col()
                            .flex_1()
                            .child(self.display(
                                title.to_uppercase(),
                                t.text,
                                self.metric(15., 17.),
                            ))
                            .child(self.panel_note(subtitle).truncate()),
                    )
                    .child(
                        self.tap("dialog-close", Choice::Close, cx)
                            .flex_none()
                            .size(px(30.))
                            .justify_center()
                            .child(self.icon(Glyph::X, 15., t.muted)),
                    ),
            )
            .child(
                col()
                    .relative()
                    .overflow_hidden()
                    .child(
                        col()
                            .id((title, self.ws.result_page()))
                            .max_h(available - px(84.))
                            .overflow_y_scroll()
                            .track_scroll(&self.dialog_scroll)
                            // Keep one full-height child. A shrinkable column
                            // can hide its last rows from the scroll extent.
                            .child(
                                col()
                                    .flex_none()
                                    .w_full()
                                    .pl(px(self.metric(12., 16.)))
                                    .pr(px(self.metric(18., 20.)))
                                    .py(px(self.metric(9., 12.)))
                                    .child(content),
                            ),
                    )
                    .child(Scrollbar::vertical(&self.dialog_scroll).mode(ScrollbarMode::Always)),
            )
            .child(
                row()
                    .flex_none()
                    .min_h(px(self.metric(36., 43.)))
                    .justify_between()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .child(
                        row()
                            .gap_2()
                            .flex_none()
                            .child(self.panel_key("Esc"))
                            .child(self.panel_note(if self.overlay == Some(Overlay::Rooms) {
                                self.room_close_label()
                            } else {
                                "Close"
                            })),
                    )
                    .child(footer),
            )
            .into_any_element()
    }

    fn panel_content(
        &mut self,
        panel: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Glyph, &'static str, String, AnyElement, AnyElement) {
        let buffer = &self.ws.buffer(self.ws.active).name;
        match panel {
            Overlay::Welcome => (
                Glyph::Mark,"Welcome to iarsee", format!("{}  /  {}",crate::VERSION,crate::CODENAME),
                self.welcome_panel(cx).into_any_element(),
                self.panel_action("What's new",Choice::Open(Overlay::About),true,cx).into_any_element()
            ),
            Overlay::Rooms => (
                Glyph::MessagesSquare,"LAN rooms","Private chat for two devices".into(),
                self.room_panel(cx).into_any_element(), self.room_footer(cx)
            ),
            Overlay::Community => (
                Glyph::Users, "Community directory", "Requires verified membership".into(),
                self.community_panel(window, cx).into_any_element(),
                self.panel_action("Close", Choice::Close, false, cx).into_any_element()
            ),
            Overlay::VoiceLab => (
                Glyph::LayoutGrid, "Synthetic voice lab", "Synthetic audio · Local loopback only".into(),
                self.voice_lab.get_or_insert_with(|| cx.new(|_| voice::VoicePanel::synthetic_only()))
                    .clone().into_any_element(),
                self.panel_action("End simulation", Choice::Close, false, cx).into_any_element()
            ),
            Overlay::Channel => (
                Glyph::Hash,"Channel manager",buffer.clone(),self.channel_panel(cx).into_any_element(),
                self.panel_note("Review every change before applying it.").into_any_element()
            ),
            Overlay::Directory => (
                Glyph::Hash,"Channel browser & WHOIS",self.ws.links[self.ws.active.0].session.name.clone(),
                self.directory_panel(cx).into_any_element(),
                self.panel_action("Join by name",Choice::Open(Overlay::Join),false,cx).into_any_element()
            ),
            Overlay::Studio => (
                Glyph::SquareTerminal,"Script Studio", format!("{}  /  Local routines and debugger",buffer),
                self.studio_panel(cx).into_any_element(),
                self.panel_action("App Studio",Choice::Open(Overlay::AppStudio),false,cx).into_any_element()
            ),
            Overlay::AppStudio => (
                Glyph::Puzzle,"App Studio","Local projects and synthetic participants".into(),
                self.creator_panel(panel,window,cx).into_any_element(),
                self.file_footer(cx).into_any_element()
            ),
            Overlay::Workspaces => (
                Glyph::LayoutGrid,"Workspace Manager","Local copies · Nothing is shared with rooms".into(),
                self.creator_panel(panel,window,cx).into_any_element(),
                self.file_footer(cx).into_any_element()
            ),
            Overlay::Pixels => (
                Glyph::Palette,"Sprite Editor","Creative Studio · Local 16 × 16 canvas".into(),
                self.creator_panel(panel,window,cx).into_any_element(),
                self.file_footer(cx).into_any_element()
            ),
            Overlay::Friends => (
                Glyph::Users,"Friends","Presence in shared conversations".into(),
                self.friends_panel(cx).into_any_element(),
                self.panel_action("Trusted contacts",Choice::Open(Overlay::Peers),false,cx).into_any_element()
            ),
            Overlay::Desktop => (
                Glyph::Palette,"Desktop & colors",format!("{}  /  Personalize your workspace",self.ws.theme.name),
                self.desktop_panel(cx).into_any_element(),
                self.panel_action("Pixel portraits",Choice::Open(Overlay::Avatars),false,cx).into_any_element()
            ),
            Overlay::Avatars => (
                Glyph::Users,"Pixel portraits","Local artwork for nicknames".into(),
                self.avatars_panel(cx).into_any_element(),
                self.panel_note("A portrait does not verify identity.").into_any_element()
            ),
            Overlay::Links => (
                Glyph::Search,"Conversation links",format!("{}  /  Review before opening",buffer),
                self.links_panel(cx).into_any_element(),
                self.panel_note("Only open links you trust.").into_any_element()
            ),
            Overlay::Shortcuts => (
                Glyph::SquareTerminal,"Keyboard shortcuts","Use the arrows to change a function key.".into(),
                self.shortcuts_panel(cx).into_any_element(),
                self.panel_action("Restore defaults",Choice::ResetKeys,false,cx).into_any_element()
            ),
            Overlay::Unread => (
                Glyph::MessagesSquare,"Unread inbox","Mentions first, then other unread conversations".into(),
                self.unread_panel(cx).into_any_element(),
                self.panel_action("Next unread",Choice::NextUnread,true,cx).into_any_element()
            ),
            Overlay::Palette => (
                Glyph::SquareTerminal,
                "Command palette",
                "Switch conversations or run a command".into(),
                self.palette(cx).into_any_element(),
                row()
                    .gap_2()
                    .child(self.panel_key("↑ ↓"))
                    .child(self.panel_note("Navigate"))
                    .child(self.panel_key("Enter"))
                    .child(self.panel_note("Select"))
                    .into_any_element(),
            ),
            Overlay::Themes => (
                Glyph::Palette,
                "Themes",
                "Choose a color palette for iarsee".into(),
                self.themes(cx).into_any_element(),
                self.panel_note("Applies immediately").into_any_element(),
            ),
            Overlay::Connect => (
                Glyph::Radio,
                "Connect to a server",
                if crate::platform::IS_MACOS { "⌘S saves a profile without the password." } else { "Ctrl+S saves a profile without the password." }.into(),
                self.connection(cx).into_any_element(),
                row()
                    .gap_2()
                    .child(self.panel_action(
                        "Profiles",
                        Choice::Open(Overlay::Profiles),
                        false,
                        cx,
                    ))
                    .child(self.panel_action("Save", Choice::SaveProfile, false, cx))
                    .child(self.panel_action("Connect", Choice::Submit, true, cx))
                    .into_any_element(),
            ),
            Overlay::Profiles => (
                Glyph::Radio,
                "Saved profiles",
                "Select a profile to review it before connecting.".into(),
                self.profile_list(cx).into_any_element(),
                self.panel_action("New connection", Choice::Open(Overlay::Connect), true, cx)
                    .into_any_element(),
            ),
            Overlay::Join => (
                Glyph::Hash,
                "Join a channel",
                format!("Network: {}", self.ws.links[self.ws.active.0].session.name),
                self.panel_field("Channel name", None, &self.prompt)
                    .into_any_element(),
                self.panel_action("Join channel", Choice::Submit, true, cx)
                    .into_any_element(),
            ),
            Overlay::Search => (
                Glyph::Search,
                "Search messages",
                format!("Searching in {buffer}"),
                self.panel_field("Message text or nickname", None, &self.prompt)
                    .child(self.panel_note("Try from:fern, is:mention or both with a keyword. Leave blank for history."))
                    .into_any_element(),
                self.panel_action("Search", Choice::Submit, true, cx)
                    .into_any_element(),
            ),
            Overlay::Appearance => (
                Glyph::Settings2,
                "Type & effects",
                "Changes are previewed live and saved locally.".into(),
                self.effects(cx).into_any_element(),
                self.panel_action(
                    "Restore defaults",
                    Choice::Style(Appearance::default()),
                    false,
                    cx,
                )
                .into_any_element(),
            ),
            Overlay::Settings => (
                Glyph::Settings2,
                "Settings",
                "Workspace preferences".into(),
                self.settings(cx).into_any_element(),
                self.panel_note("Preferences are saved locally")
                    .into_any_element(),
            ),
            Overlay::LocalApp => (
                Glyph::Puzzle,
                "App",
                format!(
                    "/app {}   ·   {}",
                    self.app_id,
                    self.ws
                        .plugins
                        .entries()
                        .into_iter()
                        .find(|e| e.id == self.app_id)
                        .and_then(|e| e.scope)
                        .map(|s| s.label())
                        .unwrap_or_else(|| "Local input only".into())
                ),
                self.app_panel(cx).into_any_element(),
                row().gap_2()
                    .child(self.panel_action("Dock",Choice::DockApp,false,cx))
                    .child(self.panel_action("Pop out",Choice::PopApp,false,cx))
                    .child(self.panel_action("Plugins", Choice::Open(Overlay::Plugins), false, cx)).into_any_element(),
            ),
            Overlay::About => unreachable!("About has a dedicated illustrated window"),
            Overlay::Catalog => (
                Glyph::Puzzle, "Plugin marketplace", "Signed packages  /  Review publisher and permissions".into(),
                self.catalog_panel(cx).into_any_element(),
                self.panel_action("Manage plugins", Choice::Open(Overlay::Plugins), false, cx).into_any_element()
            ),
            Overlay::Peers => (
                Glyph::Users, "Trusted contacts", "Tailcat  /  Experimental  ·  Separate from IRC".into(),
                self.contact_panel(cx).into_any_element(),
                self.contact_footer(cx)
            ),
            Overlay::Demos => (
                Glyph::LayoutGrid,
                "App demos",
                "Select a demo to review its permissions.".into(),
                self.demos(cx).into_any_element(),
                self.panel_action("Manage plugins", Choice::Open(Overlay::Plugins), false, cx)
                    .into_any_element(),
            ),
            Overlay::Review => (
                Glyph::Puzzle,
                "App permissions",
                format!("Installed package: {}", self.app_id),
                self.plugin_panel(cx).into_any_element(),
                self.panel_action("All demos", Choice::Open(Overlay::Demos), false, cx)
                    .into_any_element(),
            ),
            Overlay::Plugins => {
                let active = self
                    .ws
                    .plugins
                    .entries()
                    .iter()
                    .filter(|e| e.enabled && e.scope.is_some())
                    .count();
                let footer = if active == 0 {
                    self.panel_action("Rescan packages",Choice::ReloadApps,false,cx)
                        .into_any_element()
                } else {
                    self.panel_action("Stop all channel apps", Choice::RevokeChannels, false, cx)
                        .into_any_element()
                };
                (
                    Glyph::Puzzle,
                    "Plugins",
                    format!("Active channel grants: {active} · session only"),
                    self.plugin_panel(cx).into_any_element(),
                    row().gap_2().child(self.panel_action("Browse",Choice::Open(Overlay::Catalog),false,cx)).child(footer).into_any_element(),
                )
            }
        }
    }

    fn panel_mark(&self, mark: Glyph, size: f32, active: bool) -> Div {
        let t = &self.ws.theme;
        row()
            .flex_none()
            .size(px(size))
            .justify_center()
            .rounded(px(t.radius.min(self.metric(4., 32.))))
            .bg(if active {
                dim(t.accent, 30)
            } else {
                rgb(t.raised)
            })
            .child(self.icon(
                mark,
                if size > 20. { 17. } else { 14. },
                if active { t.accent } else { t.muted },
            ))
    }

    pub(super) fn panel_note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .text_color(rgb(self.ws.theme.muted))
            .child(text.into())
    }

    fn panel_key(&self, label: &'static str) -> Div {
        let t = &self.ws.theme;
        tag(label, t.muted)
            .px_1()
            .rounded(px(2.))
            .border_1()
            .border_b_2()
            .border_color(rgb(t.border))
            .bg(rgb(t.raised))
    }

    pub(super) fn panel_action(
        &self,
        label: &'static str,
        choice: Choice,
        primary: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let hover = if primary { t.secondary } else { t.surface };
        let pressed = t.muted;
        row()
            .id(label)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| this.act(choice.clone(), w, cx)))
            .hover(move |s| s.bg(rgb(hover)))
            .active(move |s| s.bg(rgb(pressed)))
            .rounded(px(t.radius.min(2.)))
            .min_h(px(28.))
            .px_3()
            .py_1()
            .justify_center()
            .gap_2()
            .border_b_2()
            .border_color(rgb(if primary { t.secondary } else { t.border }))
            .bg(if primary {
                rgb(t.accent)
            } else {
                rgb(t.raised)
            })
            .text_color(rgb(if primary { t.bg } else { t.text }))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .when(primary, |s| {
                s.child(self.icon(Glyph::ChevronRight, 12., t.bg))
            })
    }

    pub(super) fn panel_input(&self, input: &Entity<InputState>) -> Div {
        let t = &self.ws.theme;
        let focused = self.focused_field == Some(input.entity_id());
        row()
            .h(px(self.metric(29., 36.)))
            .px_2()
            .rounded(px(t.radius.min(2.)))
            .border_1()
            .border_color(if focused {
                dim(t.accent, 175)
            } else {
                rgb(t.border)
            })
            .bg(rgb(t.bg))
            .text_size(px(13.))
            .gap_1()
            .child(
                div()
                    .size(px(4.))
                    .bg(rgb(if focused { t.accent } else { t.border })),
            )
            .child(
                Input::new(input)
                    .appearance(false)
                    .when(self.ws.compact, |input| input.small()),
            )
    }

    pub(super) fn panel_field(
        &self,
        title: &'static str,
        detail: Option<&'static str>,
        input: &Entity<InputState>,
    ) -> Div {
        col()
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .gap_2()
                    .child(tag(title, self.ws.theme.text))
                    .children(detail.map(|text| self.panel_note(text))),
            )
            .child(self.panel_input(input))
    }

    fn palette(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let choices = self.choices(cx);
        let list = choices.iter().enumerate().map(|(index, (text, action))| {
            let active = self.choice == index;
            let (mark, detail) = match action {
                Choice::Switch(key) => {
                    let name = &self.ws.buffer(*key).name;
                    let mark = if key.1 == 0 {
                        Glyph::Radio
                    } else if self.ws.links[key.0].session.channel_target(name).is_some() {
                        Glyph::Hash
                    } else {
                        Glyph::MessagesSquare
                    };
                    (mark, self.ws.links[key.0].session.name.clone())
                }
                Choice::Run(_) => (Glyph::SquareTerminal, "Command".into()),
                Choice::Invoke(..) => (Glyph::Puzzle, "Local app".into()),
                Choice::LoadProfile(_) => (Glyph::Radio, "Profile".into()),
                Choice::Draft(_) => (Glyph::ArrowUp, "Compose".into()),
                Choice::Room(_) => (Glyph::MessagesSquare, "LAN room".into()),
                Choice::Open(p) => (
                    match p {
                        Overlay::Connect => Glyph::Radio,
                        Overlay::Search => Glyph::Search,
                        Overlay::Join => Glyph::Plus,
                        Overlay::Themes => Glyph::Palette,
                        Overlay::Plugins => Glyph::Puzzle,
                        Overlay::About => Glyph::Mark,
                        _ => Glyph::Settings2,
                    },
                    "Tool".into(),
                ),
                _ => (Glyph::LayoutGrid, "View".into()),
            };
            self.tap(("palette-choice", index), action.clone(), cx)
                .h(px(28.))
                .gap_2()
                .px_2()
                .border_1()
                .border_color(dim(t.accent, if active { 90 } else { 0 }))
                .bg(dim(t.accent, if active { 26 } else { 0 }))
                .child(self.panel_mark(mark, 20., active))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(13.))
                        .child(text.clone()),
                )
                .child(self.panel_note(detail).max_w(px(120.)).truncate())
        });
        col()
            .gap_2()
            .child(self.panel_field("Filter conversations and commands", None, &self.prompt))
            .child(
                col()
                    .gap_0p5()
                    .children(list)
                    .children(choices.is_empty().then(|| {
                        self.panel_note("No matching conversations or commands.")
                            .py_3()
                    })),
            )
    }

    fn profile_list(&self, cx: &Context<Self>) -> Div {
        const PAGE: usize = 5;
        let t = &self.ws.theme;
        let profiles = &self.ws.profiles;
        let start = self.choice / PAGE * PAGE;
        let count = profiles.len();
        if count == 0 {
            return col().gap_2().py_3()
                .child(tag("No saved networks yet", t.text))
                .child(self.panel_note("Choose New connection, enter a server and nickname, then click Save. Profiles stay on this PC."));
        }
        col()
            .gap_1()
            .children(
                profiles
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(PAGE)
                    .map(|(i, p)| {
                        let selected = i == self.choice;
                        let confirm = self.forget == Some(i);
                        let detail = if confirm {
                            if p.tls {
                                "Remove profile and saved login?".into()
                            } else {
                                format!("Forget {} on this PC?", p.nick)
                            }
                        } else {
                            format!(
                                "{}  ·  {}  ·  {}",
                                p.nick,
                                if p.tls { "TLS" } else { "Unencrypted" },
                                p.channels.join(", ")
                            )
                        };
                        row()
                            .gap_1()
                            .border_1()
                            .border_color(rgb(if selected { t.accent } else { t.border }))
                            .bg(rgb(t.bg))
                            .pr_1()
                            .child(
                                self.tap(("profile", i), Choice::LoadProfile(i), cx)
                                    .min_w_0()
                                    .flex_1()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .child(self.panel_mark(Glyph::Radio, 22., selected))
                                    .child(
                                        col()
                                            .flex_1()
                                            .child(div().truncate().child(p.address()))
                                            .child(
                                                self.panel_note(detail)
                                                    .truncate()
                                                    .when(confirm || !p.tls, |d| {
                                                        d.text_color(rgb(t.warning))
                                                    }),
                                            ),
                                    ),
                            )
                            .when(confirm, |r| {
                                r.child(
                                    self.tap(("cancel-forget", i), Choice::CancelForget, cx)
                                        .p_2()
                                        .child(tag("Cancel", t.text)),
                                )
                            })
                            .child(
                                self.tap(
                                    ("forget", i),
                                    if confirm {
                                        Choice::ConfirmForget(i)
                                    } else {
                                        Choice::ForgetProfile(i)
                                    },
                                    cx,
                                )
                                .p_2()
                                .child(if confirm {
                                    tag("Remove", t.danger)
                                } else {
                                    tag("Forget…", t.muted)
                                }),
                            )
                    }),
            )
            .child(
                row()
                    .pt_1()
                    .justify_between()
                    .child(self.panel_note(format!(
                        "{}–{} of {count}   ·   ↑ ↓ select, Enter opens",
                        start + 1,
                        (start + PAGE).min(count)
                    )))
                    .when(start > 0, |r| {
                        r.child(self.panel_action(
                            "Previous",
                            Choice::ProfilePage(start - PAGE),
                            false,
                            cx,
                        ))
                    })
                    .when(start + PAGE < count, |r| {
                        r.child(self.panel_action(
                            "Next",
                            Choice::ProfilePage(start + PAGE),
                            false,
                            cx,
                        ))
                    }),
            )
    }

    fn connection(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        col()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(
                        self.panel_field("Server address", Some("host:port"), &self.prompt)
                            .flex_1(),
                    )
                    .child(self.panel_field("Nickname", None, &self.nick).w(px(148.))),
            )
            .child(self.panel_field(
                "Auto-join channels",
                Some("Comma separated · no keys"),
                &self.channels,
            ))
            .when(self.tls, |s| {
                s.child(
                    row()
                        .gap_2()
                        .child(
                            self.panel_field("SASL account", None, &self.account)
                                .flex_1(),
                        )
                        .child(
                            self.panel_field("SASL password", None, &self.password)
                                .flex_1(),
                        ),
                )
            })
            .child(
                self.tap("connect-tls", Choice::Tls, cx)
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(rgb(t.border))
                    .child(self.panel_checkbox(self.tls))
                    .child(
                        col()
                            .gap_0p5()
                            .child(tag("Use TLS", t.text))
                            .child(if self.tls {
                                self.panel_note("Encrypt the connection to the server.")
                            } else {
                                self.panel_note("Traffic is unencrypted. SASL is disabled.")
                                    .text_color(rgb(t.warning))
                            }),
                    ),
            )
            .when(self.tls, |s| {
                s.child(self.panel_note(format!(
                    "{} · saved TLS profiles only",
                    crate::credentials::PROVIDER
                )))
                .child(
                    row()
                        .gap_2()
                        .child(self.panel_action("Load login", Choice::Login("load"), false, cx))
                        .child(self.panel_action("Save login", Choice::Login("save"), false, cx))
                        .child(self.panel_action(
                            "Forget login",
                            Choice::Login("forget"),
                            false,
                            cx,
                        )),
                )
            })
    }

    fn panel_checkbox(&self, checked: bool) -> Div {
        let t = &self.ws.theme;
        row()
            .flex_none()
            .w(px(31.))
            .h(px(16.))
            .px(px(2.))
            .when(checked, |b| b.justify_end())
            .rounded(px(2.))
            .border_1()
            .border_color(rgb(if checked { t.accent } else { t.border }))
            .bg(if checked {
                dim(t.accent, 36)
            } else {
                rgb(t.bg)
            })
            .child(
                row()
                    .h(px(10.))
                    .w(px(12.))
                    .justify_center()
                    .gap(px(2.))
                    .bg(rgb(if checked { t.accent } else { t.muted }))
                    .children((0..2).map(|_| div().w(px(1.)).h(px(6.)).bg(dim(t.bg, 140)))),
            )
    }

    fn themes(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        col()
            .gap_2()
            .children(self.theme_list.iter().enumerate().map(|(index, theme)| {
                let active = t.name == theme.name;
                let name = theme.name.clone();
                let edge = theme.accent;
                row()
                    .id(("theme-swatch", index))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.act(Choice::Theme(name.clone()), w, cx)
                    }))
                    .hover(move |s| s.border_color(rgb(edge)))
                    .rounded(px(2.))
                    .gap_3()
                    .pl_3()
                    .h(px(54.))
                    .flex_none()
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(if active { t.accent } else { t.border }))
                    .bg(rgb(theme.surface))
                    .child(
                        row()
                            .flex_none()
                            .p(px(2.))
                            .gap(px(1.))
                            .rounded(px(2.))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .bg(rgb(theme.bg))
                            .children(
                                [theme.surface, theme.raised, theme.accent, theme.secondary]
                                    .into_iter()
                                    .map(|color| div().w(px(10.)).h(px(17.)).bg(rgb(color))),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(rgb(theme.text))
                            .child(theme.name.clone()),
                    )
                    .children(active.then(|| self.display("ON", theme.accent, 11.)))
                    .child(landscape::channel_art(
                        theme,
                        true,
                        if theme.artwork == theme::Artwork::Vermont {
                            "#lounge"
                        } else {
                            ["#rust", "#hardware", "#lounge"][index % 3]
                        },
                        self.ws.appearance.pixel_icons,
                        None,
                    ))
            }))
    }

    fn effects(&self, cx: &Context<Self>) -> Div {
        let a = self.ws.appearance;
        let t = &self.ws.theme;
        let sample = "12:48   <nova>   Signal check.  Il1  O0";
        let preview = self
            .ink_line(sample, t.text, 13., 20., 380.)
            .unwrap_or_else(|| div().font_family("Geist").text_size(px(13.)).child(sample));
        let clean = Appearance {
            pixel_chat: false,
            pixel_ui: false,
            pixel_icons: false,
            texture: false,
            glow: false,
            ..Appearance::default()
        };
        col()
            .gap_1()
            .child(
                row()
                    .p_2()
                    .bg(rgb(t.bg))
                    .border_l_2()
                    .border_color(rgb(t.accent))
                    .child(preview),
            )
            .child(
                row()
                    .gap_2()
                    .py_1()
                    .child(self.panel_action(
                        "Phosphor",
                        Choice::Style(Appearance::default()),
                        false,
                        cx,
                    ))
                    .child(self.panel_action(
                        "Hybrid",
                        Choice::Style(Appearance {
                            pixel_chat: false,
                            ..Appearance::default()
                        }),
                        false,
                        cx,
                    ))
                    .child(self.panel_action("Smooth", Choice::Style(clean), false, cx)),
            )
            .children(
                [
                    (
                        "Pixel interface",
                        a.pixel_ui,
                        Appearance {
                            pixel_ui: !a.pixel_ui,
                            ..a
                        },
                    ),
                    (
                        "Pixel chat",
                        a.pixel_chat,
                        Appearance {
                            pixel_chat: !a.pixel_chat,
                            ..a
                        },
                    ),
                    (
                        "Pixel controls",
                        a.pixel_icons,
                        Appearance {
                            pixel_icons: !a.pixel_icons,
                            ..a
                        },
                    ),
                    ("Edge glow", a.glow, Appearance { glow: !a.glow, ..a }),
                    (
                        "Scanlines inside letters",
                        a.texture,
                        Appearance {
                            texture: !a.texture,
                            ..a
                        },
                    ),
                    (
                        "Header artwork",
                        a.artwork,
                        Appearance {
                            artwork: !a.artwork,
                            ..a
                        },
                    ),
                    (
                        "Motion",
                        a.motion,
                        Appearance {
                            motion: !a.motion,
                            ..a
                        },
                    ),
                ]
                .into_iter()
                .map(|(name, on, prefs)| {
                    self.tap(name, Choice::Style(prefs), cx)
                        .h(px(26.))
                        .px_2()
                        .justify_between()
                        .border_b_1()
                        .border_color(rgb(t.border))
                        .child(name)
                        .child(self.panel_checkbox(on))
                }),
            )
    }

    fn settings(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        col()
            .gap_2()
            .children(
                [
                    (
                        "Compact layout",
                        "Smaller type, tight rows and slim panels.",
                        self.ws.compact,
                        Choice::Density,
                    ),
                    (
                        "Restore workspace",
                        "Remember window and pane positions. Connections stay manual.",
                        self.layout_enabled(),
                        Choice::Layout,
                    ),
                    (
                        "Desktop alerts",
                        "Signal new mentions when iarsee is in the background.",
                        self.ws.automation.config.flash,
                        Choice::Run(
                            if self.ws.automation.config.flash {
                                "/notify off"
                            } else {
                                "/notify on"
                            }
                            .into(),
                        ),
                    ),
                    (
                        "Save channel history",
                        "Store live channel chat on this device.",
                        self.ws.logging,
                        Choice::Logs,
                    ),
                    (
                        "Show member list",
                        "Show channel members alongside the conversation.",
                        self.ws.members,
                        Choice::Run("/users".into()),
                    ),
                ]
                .into_iter()
                .map(|(title, detail, checked, action)| {
                    self.tap(title, action, cx)
                        .gap_3()
                        .p_3()
                        .border_1()
                        .border_color(rgb(t.border))
                        .child(
                            col()
                                .flex_1()
                                .gap_1()
                                .child(tag(title, t.text))
                                .child(self.panel_note(detail)),
                        )
                        .child(self.panel_checkbox(checked))
                }),
            )
            .child(
                row()
                    .gap_2()
                    .child(self.panel_action("Themes", Choice::Open(Overlay::Themes), false, cx))
                    .child(self.panel_action(
                        "Type & effects",
                        Choice::Open(Overlay::Appearance),
                        false,
                        cx,
                    ))
                    .child(self.panel_action("Plugins", Choice::Open(Overlay::Plugins), false, cx)),
            )
    }

    fn demos(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let entries = self.ws.plugins.entries();
        let demos = [
            (
                "studio",
                Glyph::LayoutGrid,
                "Try interactive tables, a pixel canvas and a local form.",
            ),
            (
                "faq",
                Glyph::MessagesSquare,
                "Automatically answer !faq topics in one channel.",
            ),
            (
                "quiz",
                Glyph::Puzzle,
                "Ask a question. Only !quiz replies reach this app.",
            ),
            (
                "traffic",
                Glyph::Columns2,
                "Count activity without reading names or messages.",
            ),
            (
                "pulse",
                Glyph::Radio,
                "Count messages and highlights in one channel.",
            ),
            (
                "poll",
                Glyph::Users,
                "Start a poll. Anyone can type vote A or vote B.",
            ),
            (
                "spark",
                Glyph::Columns2,
                "Plot sample 17 from chat. Port of holman/spark.",
            ),
            (
                "beacon",
                Glyph::Radio,
                "Ping two local peers with Tailcat for Rust.",
            ),
            (
                "duet",
                Glyph::MessagesSquare,
                "Pair with a trusted friend over Tailcat.",
            ),
            (
                "tally",
                Glyph::Plus,
                "Count two options with local buttons.",
            ),
            (
                "message-counter",
                Glyph::Hash,
                "Show a notice every five offline messages.",
            ),
        ];
        col().gap_1().children(
            demos
                .into_iter()
                .enumerate()
                .filter_map(|(i, (id, g, hint))| {
                    let entry = entries.iter().find(|e| e.id == id)?;
                    let native = entry.app.as_ref().is_some_and(|a| a.native);
                    let color = if native { t.secondary } else { t.accent };
                    let title = if id == "message-counter" {
                        "Message counter".to_owned()
                    } else {
                        entry.title.clone()
                    };
                    Some(
                        self.tap(("demo", i), Choice::Review(id.into()), cx)
                            .h(px(41.))
                            .flex_none()
                            .px_2()
                            .gap_2()
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(t.bg))
                            .child(
                                row()
                                    .size(px(29.))
                                    .justify_center()
                                    .bg(dim(color, 24))
                                    .child(self.icon(g, 17., color)),
                            )
                            .child(
                                col()
                                    .flex_1()
                                    .child(row().justify_between().child(title).child(
                                        self.display(
                                            if entry.enabled {
                                                "ON"
                                            } else if native {
                                                "NATIVE"
                                            } else {
                                                "WASM"
                                            },
                                            color,
                                            10.,
                                        ),
                                    ))
                                    .child(self.panel_note(hint).truncate()),
                            )
                            .child(self.icon(Glyph::ChevronRight, 12., t.muted)),
                    )
                }),
        )
    }

    fn plugin_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let mut entries = self.ws.plugins.entries();
        if self.overlay == Some(Overlay::Review) {
            entries.retain(|e| e.id == self.app_id);
        }
        let empty = entries.is_empty();
        let cards = entries.into_iter().enumerate().map(|(i, e)| {
            let verb = if e.enabled { "disable" } else { "enable" };
            let mut button = if e.enabled {
                "Disable"
            } else if e.command {
                "Enable"
            } else {
                "Enable & grant"
            };
            let mut action = Choice::Grant(format!("{verb} {}", e.id));
            let mut available = true;
            let scope = if let Some(spec) = &e.app {
                let bound = e
                    .scope
                    .clone()
                    .or_else(|| self.ws.app_scope().filter(|_| spec.scoped()));
                let destination = bound.as_ref().map(|s| s.label()).unwrap_or_else(|| {
                    if spec.scoped() {
                        "Select a channel first".into()
                    } else {
                        "Local only".into()
                    }
                });
                if !e.enabled {
                    available = spec.approved && (!spec.scoped() || bound.is_some());
                    button = if spec.reply && !spec.native {
                        "Allow automatic replies"
                    } else if spec.isolated {
                        "Run isolated"
                    } else if spec.native {
                        "Trust & run"
                    } else if spec.scoped() {
                        "Allow & open"
                    } else {
                        "Enable"
                    };
                    action = Choice::StartApp(Box::new(e.clone()), bound);
                }
                let runtime = if !spec.native {
                    "Sandboxed Wasm"
                } else if !spec.approved {
                    "Native locked · --isolated-app or --native-app + absolute path"
                } else if spec.isolated {
                    if cfg!(windows) {"Windows AppContainer"} else if cfg!(target_os="macos") {"macOS Seatbelt"} else {"Linux bubblewrap"}
                } else {
                    "NATIVE · full user access"
                };
                let read = if spec.read {
                    " · all new chat + nicks".into()
                } else if spec.commands {
                    format!(" · !{} requests + nicks", e.id)
                } else {
                    String::new()
                };
                let activity = if spec.activity {
                    " · activity types (no names or text)"
                } else {
                    ""
                };
                let draft = if spec.draft { " · suggest drafts" } else { "" };
                let storage = if spec.storage { " · save 1 KiB locally" } else { "" };
                format!(
                    "{runtime} /app {} · {destination}{read}{activity}{draft}{storage}",
                    e.id
                )
            } else if e.command {
                format!(
                    "/app {} · Receives only your arguments and button presses.",
                    e.id
                )
            } else {
                "demo.channel-chat · Reads new iarsee Lab channel messages and nicknames.".into()
            };
            let state = self.display(
                if e.enabled { "ON" } else { "OFF" },
                if e.enabled { t.accent } else { t.muted },
                11.,
            );
            let controls = row()
                .gap_2()
                .when(available, |r| {
                    r.child(self.panel_action(button, action, !e.enabled, cx))
                })
                .when(e.enabled && e.command, |r| {
                    r.child(self.panel_action(
                        "Open",
                        Choice::Invoke(e.id, String::new()),
                        true,
                        cx,
                    ))
                });
            col()
                .id(("plugin", i))
                .gap_2()
                .p_2()
                .flex_none()
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.bg))
                .child(
                    row()
                        .gap_2()
                        .child(div().flex_1().truncate().child(e.title))
                        .child(state),
                )
                .child(self.panel_note(scope))
                .when_some(e.publisher,|s,publisher|s.child(self.panel_note(format!("Verified publisher key: {publisher}")).text_color(rgb(t.accent))))
                .when(e.app.as_ref().is_some_and(|a|a.reply),|s|s.child(self.panel_note("Sends public replies without review · up to one every 10 seconds in this channel.").text_color(rgb(t.warning))))
                .when_some(
                    e.app.as_ref().and_then(|spec| {
                        Some((spec, spec.fingerprint.as_deref()?.split_at_checked(32)?))
                    }),
                    |s, (spec, (first, second))| {
                        s.child(
                            col()
                                .gap_1()
                                .child(tag(
                                    if spec.isolated { "Isolated launch · no network access requested" } else { "Outside the sandbox · can use files and the network" },
                                    t.warning,
                                ))
                                .child(self.panel_note(spec.file_label()))
                                .child(self.panel_note(format!("SHA-256: {first}")))
                                .child(self.panel_note(second.to_owned())),
                        )
                    },
                )
                .when_some(e.error, |s, reason| {
                    s.child(self.panel_note(reason).text_color(rgb(t.danger)))
                })
                .when(e.missed > 0, |s| s.child(self.missed_events(e.missed)))
                .child(controls)
        });
        let warning =
            "No DMs or history. Unmarked packages are unsigned. Review each grant before starting.";
        col()
            .gap_2()
            .when(empty, |s| {
                s.child(self.panel_note("No local packages found."))
            })
            .children(cards)
            .child(self.panel_note(warning))
    }

    fn missed_events(&self, missed: u64) -> Div {
        self.panel_note(format!(
            "Missed events: {missed}. Results may be incomplete."
        ))
        .text_color(rgb(self.ws.theme.warning))
    }

    pub(super) fn app_panel(&self, cx: &Context<Self>) -> Div {
        self.app_surface(&self.app_id, &self.form_input, false, cx)
    }
    pub(super) fn app_surface(
        &self,
        id: &str,
        field: &Entity<InputState>,
        detached: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let Some(entry) = self
            .ws
            .plugins
            .entries()
            .into_iter()
            .find(|e| e.id == id && e.command)
        else {
            return col().child(self.panel_note("App unavailable. Check the plugin manager."));
        };
        if !entry.enabled {
            return col().child(
                self.panel_note(
                    entry
                        .error
                        .unwrap_or_else(|| "App stopped. Review its grant to start again.".into()),
                ),
            );
        }
        col()
            .flex_none()
            .gap_3()
            .when(entry.missed > 0, |s| {
                s.child(self.missed_events(entry.missed))
            })
            .child(
                col()
                    .flex_none()
                    .border_l_2()
                    .border_color(rgb(t.accent))
                    .p_2()
                    .bg(rgb(t.bg))
                    .gap_2()
                    .child(self.widgets(&entry, field, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .children(entry.actions.iter().enumerate().map(|(i, action)| {
                        self.tap(
                            ("app-action", i),
                            Choice::AppAction(entry.id.clone(), action.clone()),
                            cx,
                        )
                        .min_w(px(62.))
                        .justify_center()
                        .px_3()
                        .h(px(30.))
                        .border_1()
                        .border_color(dim(t.accent, 150))
                        .bg(dim(t.accent, 22))
                        .text_color(rgb(t.accent))
                        .child(action.clone())
                    })),
            )
            .when_some(entry.draft, |s, text| {
                s.child(
                    col()
                        .gap_2()
                        .child(self.display("DRAFT PREVIEW", t.secondary, 12.))
                        .child(div().p_2().bg(rgb(t.bg)).child(text.clone()))
                        .when(detached, |s| {
                            s.child(self.panel_note("Review this draft in the main app panel."))
                        })
                        .when(!detached, |s| {
                            s.child(row().child(self.panel_action(
                                "Insert into composer",
                                Choice::UseDraft(entry.id, text),
                                true,
                                cx,
                            )))
                        }),
                )
            })
    }

    fn result_rows(&self, lines: &[Line]) -> Div {
        let t = &self.ws.theme;
        // Let the dialog scroll the full page instead of compressing its cards.
        col()
            .flex_none()
            .gap_2()
            .children(lines.is_empty().then(|| {
                col()
                    .gap_1()
                    .py_3()
                    .child(tag("No messages found", t.text))
                    .child(self.panel_note("Try a different word or nickname."))
            }))
            .children(lines.iter().map(|line| {
                let content: String = formatting::parse(&line.text)
                    .into_iter()
                    .map(|span| span.text)
                    .collect();
                col()
                    .flex_none()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded(px(t.radius))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.bg))
                    .child(
                        row()
                            .gap_2()
                            .child(self.panel_note(line.time.clone()).flex_none())
                            .child(tag(line.nick.clone(), name_color(&line.nick, t)).truncate()),
                    )
                    .child(div().text_size(px(13.)).child(content))
            }))
    }
}
