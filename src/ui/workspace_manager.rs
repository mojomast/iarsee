//! Offline template editor. Only validated suggestions cross the clipboard boundary.
use super::*;
use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, Launcher, Panel, Permission, PermissionRequest,
    PersonalPreferences, Resource, SharedSuggestions, Template, Theme as SuggestedTheme, Widget,
};
use std::sync::Arc;

const PRESETS: [BundledTemplate; 4] = [
    BundledTemplate::Classic,
    BundledTemplate::Friends,
    BundledTemplate::CreativeStudio,
    BundledTemplate::Developer,
];
const THEMES: [SuggestedTheme; 3] = [
    SuggestedTheme::Classic,
    SuggestedTheme::Studio,
    SuggestedTheme::Terminal,
];
const PANELS: [Panel; 5] = [
    Panel::Chat,
    Panel::Widget(Widget::ChannelList),
    Panel::Widget(Widget::MemberList),
    Panel::Application(Application::PixelBoard),
    Panel::Application(Application::Checklist),
];
const HELP_TOPICS: [Resource; 3] = [
    Resource::ChatHelp,
    Resource::PixelBoardHelp,
    Resource::ChecklistHelp,
];

fn help_panel(topic: Resource) -> Panel {
    match topic {
        Resource::ChatHelp => Panel::Chat,
        Resource::PixelBoardHelp => Panel::Application(Application::PixelBoard),
        Resource::ChecklistHelp => Panel::Application(Application::Checklist),
    }
}

fn can_edit_help(shared: &SharedSuggestions, topic: Resource) -> bool {
    // A valid import may already include help for an absent panel. Allow removal.
    shared.resources.contains(&topic) || shared.layout.panels().any(|&p| p == help_panel(topic))
}

fn edit_request(application: Application) -> PermissionRequest {
    PermissionRequest {
        application,
        permission: Permission::EditSharedContent,
    }
}

fn toggle<T: PartialEq>(entries: &mut Vec<T>, value: T) {
    if let Some(index) = entries.iter().position(|entry| *entry == value) {
        entries.remove(index);
    } else {
        entries.push(value);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Preset(BundledTemplate),
    Local(usize),
}

struct Local {
    source: &'static str,
    display_name: Option<String>,
    original: Template,
    launcher: Launcher,
}

const NAME_BYTES: usize = 48;
type Feedback = Result<&'static str, &'static str>;

fn check_name(text: &str) -> Result<(), &'static str> {
    if text.len() > NAME_BYTES || text.contains(crate::plugins::unsafe_display_char) {
        return Err("Use one line of plain text, up to 48 UTF-8 bytes.");
    }
    Ok(())
}

pub(super) struct Manager {
    generation: Arc<()>,
    copies: Vec<Local>,
    selected: Selection,
    pending: Option<Template>,
    focus_apply: bool,
    feedback: Feedback,
    name_input: Option<Entity<InputState>>,
    name_feedback: Feedback,
}

impl Manager {
    pub(super) fn new() -> Self {
        Self {
            generation: Arc::new(()),
            copies: Vec::new(),
            selected: Selection::Preset(BundledTemplate::Classic),
            pending: None,
            focus_apply: false,
            feedback: Ok(""),
            name_input: None,
            name_feedback: Ok(""),
        }
    }

    // Compare by pointer: equal templates can belong to different copies or reviews.
    pub(super) fn generation(&self) -> Arc<()> {
        self.generation.clone()
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = Arc::new(());
        self.focus_apply = false;
        // A new field also discards selection, undo history and queued input.
        self.name_input = None;
        self.name_feedback = Ok("");
    }

    fn accepts(&self, generation: &Arc<()>, overlay: Option<Overlay>, blocked: bool) -> bool {
        overlay == Some(Overlay::Workspaces)
            && !blocked
            && Arc::ptr_eq(&self.generation, generation)
    }

    fn select(&mut self, selection: Selection) {
        self.selected = selection;
        self.invalidate();
    }

    fn identity(&self, index: usize) -> String {
        format!("{} #{}", self.copies[index].source, index + 1)
    }

    fn rename(&mut self, text: &str) -> Feedback {
        if self.reviewing() {
            return Err("Finish reviewing the template first.");
        }
        let local = self.local_mut()?;
        check_name(text)?;
        let name = text.trim();
        local.display_name = (!name.is_empty()).then(|| name.to_owned());
        self.invalidate();
        Ok(if name.is_empty() {
            "Default name restored."
        } else {
            "Name saved for this session."
        })
    }

    fn submit_name(&mut self, cx: &Context<Iarsee>) {
        if let Some(input) = &self.name_input {
            let value = input.read(cx).value();
            self.name_feedback = self.rename(&value);
        }
    }

    pub(super) fn selected_launcher(&self) -> Option<&Launcher> {
        match self.selected {
            Selection::Local(i) => Some(&self.copies[i].launcher),
            Selection::Preset(_) => None,
        }
    }

    pub(super) fn selected_launcher_mut(&mut self) -> Option<&mut Launcher> {
        if self.reviewing() {
            return None;
        }
        match self.selected {
            Selection::Local(i) => Some(&mut self.copies[i].launcher),
            Selection::Preset(_) => None,
        }
    }

    pub(super) fn selected_template(&self) -> Template {
        match self.selected {
            Selection::Preset(preset) => preset.template(),
            Selection::Local(i) => self.copies[i].launcher.manifest().template(),
        }
    }

    fn add(&mut self, source: &'static str, launcher: Launcher) -> Feedback {
        let index = self.copies.len();
        if index >= 16 {
            return Err(
                "This launch already has 16 local workspaces. Export the templates you want to keep.",
            );
        }
        if self
            .copies
            .iter()
            .any(|copy| copy.launcher.manifest().id() == launcher.manifest().id())
        {
            return Err("Could not allocate a separate workspace identity. Try again.");
        }
        self.copies.push(Local {
            source,
            display_name: None,
            original: launcher.manifest().template(),
            launcher,
        });
        self.select(Selection::Local(index));
        self.pending = None;
        Ok("New local copy. Each app starts pending.")
    }

    fn copy_selected(&mut self) -> Feedback {
        if self.reviewing() {
            return Err("Finish reviewing the template first.");
        }
        let (source, result) = match self.selected {
            Selection::Preset(preset) => (preset.name(), Launcher::new(&preset.template())),
            Selection::Local(i) => {
                let local = &self.copies[i];
                (local.source, local.launcher.duplicate())
            }
        };
        self.add(
            source,
            result.map_err(|_| "Could not create a fresh workspace.")?,
        )
    }

    pub(super) fn reviewing(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn review_file(&mut self, template: Template) {
        self.invalidate();
        self.pending = Some(template);
        self.feedback = Ok("");
    }

    fn review_json(&mut self, bytes: &[u8]) -> Feedback {
        self.invalidate();
        self.pending = Template::import_json(bytes).ok();
        if self.pending.is_none() {
            return Err("Copy a valid workspace template (JSON, up to 8 KiB) and try again.");
        }
        Ok("")
    }

    fn apply_import(&mut self) -> Feedback {
        let reviewed = self.pending.as_ref().ok_or("Review a template first.")?;
        let launcher =
            Launcher::new(reviewed).map_err(|_| "Could not create a fresh workspace.")?;
        self.add("Imported", launcher)
    }

    // Only the confirmed, device-bound storage review can supply preferences.
    // File, clipboard and room suggestions all use apply_import instead.
    pub(super) fn restore_protected(
        &mut self,
        template: &Template,
        preferences: PersonalPreferences,
    ) -> Result<(), &'static str> {
        if self.reviewing() {
            return Err("Finish reviewing the template first.");
        }
        let mut launcher =
            Launcher::new(template).map_err(|_| "Could not restore this workspace.")?;
        *launcher.preferences_mut() = preferences;
        let message = self.add("Restored", launcher)?;
        self.feedback = Ok(message);
        Ok(())
    }

    fn personalize(&mut self, change: impl FnOnce(&mut PersonalPreferences)) -> Feedback {
        let launcher = self
            .selected_launcher_mut()
            .ok_or("Select a local copy first.")?;
        change(launcher.preferences_mut());
        self.invalidate();
        Ok("Local view changed. Save a protected copy to keep it across launches.")
    }

    fn decline_import(&mut self) -> Feedback {
        self.invalidate();
        self.pending = None;
        Ok("Import declined. Your selection is unchanged.")
    }

    fn export(&self) -> Result<String, &'static str> {
        let bytes = self
            .selected_template()
            .export_json()
            .map_err(|_| "Could not export this template.")?;
        String::from_utf8(bytes).map_err(|_| "Could not encode this template.")
    }

    fn local_mut(&mut self) -> Result<&mut Local, &'static str> {
        match self.selected {
            Selection::Local(i) => Ok(&mut self.copies[i]),
            Selection::Preset(_) => Err("Make a local copy to edit this preset."),
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut SharedSuggestions)) -> Feedback {
        if self.reviewing() {
            return Err("Finish reviewing the template before editing this copy.");
        }
        let launcher = &mut self.local_mut()?.launcher;
        let mut draft = launcher.manifest().shared().clone();
        change(&mut draft);
        let template = Template::new(draft).map_err(|_| "Invalid template change.")?;
        launcher
            .update_shared(&template)
            .map_err(|_| "Could not update the template.")?;
        self.invalidate();
        Ok("")
    }

    fn toggle_help(&mut self, topic: Resource) -> Feedback {
        if !can_edit_help(self.local_mut()?.launcher.manifest().shared(), topic) {
            return Err("This help topic has no panel in the layout.");
        }
        self.edit(|draft| toggle(&mut draft.resources, topic))
    }

    fn toggle_request(&mut self, app: Application) -> Feedback {
        self.edit(|draft| toggle(&mut draft.permission_requests, edit_request(app)))
    }

    fn set_panel(&mut self, panel: Panel, primary: Option<bool>) -> Feedback {
        self.edit(|draft| {
            let layout = &mut draft.layout;
            layout.primary.retain(|&p| p != panel);
            layout.secondary.retain(|&p| p != panel);
            match primary {
                Some(true) => layout.primary.push(panel),
                Some(false) => layout.secondary.push(panel),
                None => {
                    draft.resources.retain(|&topic| help_panel(topic) != panel);
                    draft
                        .permission_requests
                        .retain(|r| Panel::Application(r.application) != panel);
                }
            }
        })
    }

    // Swap neighboring slots, including across the boundary between the two regions.
    fn swap(&mut self, first: usize) -> Feedback {
        self.edit(|draft| {
            let layout = &mut draft.layout;
            let mut slots = layout.primary.iter_mut().chain(&mut layout.secondary);
            if let (Some(a), Some(b)) = (slots.nth(first), slots.next()) {
                std::mem::swap(a, b);
            }
        })
    }

    fn revert(&mut self) -> Feedback {
        let local = self.local_mut()?;
        local
            .launcher
            .update_shared(&local.original)
            .map_err(|_| "Could not revert this copy.")?;
        self.invalidate();
        Ok("Restored the suggestions this copy started with.")
    }

    fn decide(&mut self, app: Application, decision: AppReview) -> Feedback {
        self.local_mut()?
            .launcher
            .review(app, decision)
            .map_err(|_| "This app is unavailable.")?;
        self.invalidate();
        Ok("")
    }
}

fn panel_name(panel: Panel) -> &'static str {
    match panel {
        Panel::Chat => "Chat",
        Panel::Widget(Widget::ChannelList) => "Channel list",
        Panel::Widget(Widget::MemberList) => "Member list",
        Panel::Application(Application::PixelBoard) => "Pixel Board",
        Panel::Application(Application::Checklist) => "Checklist",
    }
}

fn theme_name(theme: SuggestedTheme) -> &'static str {
    match theme {
        SuggestedTheme::Classic => "Classic",
        SuggestedTheme::Studio => "Studio",
        SuggestedTheme::Terminal => "Terminal",
    }
}

impl Iarsee {
    pub(super) fn workspace_file_key(
        &mut self,
        k: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay != Some(Overlay::Workspaces)
            || self.menu.is_some()
            || self.ws.results.is_some()
            || self.creator_storage.blocking()
            || self.file_pending()
            || !self.panel_focus.is_focused(window)
            || k.modifiers.alt
        {
            return false;
        }
        if !self.workspace_manager.reviewing() {
            if !crate::platform::primary_modifier(&k.modifiers) {
                return false;
            }
            let action = match (k.key.as_str(), k.modifiers.shift) {
                ("o", false) => Choice::DefinitionFile(false),
                ("s", false) => Choice::DefinitionFile(true),
                ("s", true) => Choice::ExportSpace,
                _ => return false,
            };
            self.act(action, window, cx);
            return true;
        }
        if k.modifiers.control || k.modifiers.platform {
            return false;
        }
        let manager = &mut self.workspace_manager;
        match k.key.as_str() {
            "tab" => manager.focus_apply = !manager.focus_apply,
            "enter" | "space" if !k.modifiers.shift => {
                manager.feedback = if manager.focus_apply {
                    manager.apply_import()
                } else {
                    manager.decline_import()
                };
                if let Some(launcher) = manager.selected_launcher() {
                    self.workspace_apps.reconcile(launcher);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn workspace_view(&self) -> (bool, u32) {
        let Some(launcher) = self.workspace_manager.selected_launcher() else {
            return (false, self.ws.theme.accent);
        };
        let accent = match launcher.effective_theme() {
            SuggestedTheme::Classic => self.ws.theme.accent,
            SuggestedTheme::Studio => self.ws.theme.secondary,
            SuggestedTheme::Terminal => 0x59bf83,
        };
        (launcher.preferences().compact, accent)
    }

    pub(super) fn workspace_action_current(&self, generation: &Arc<()>) -> bool {
        self.workspace_manager.accepts(
            generation,
            self.overlay,
            self.creator_storage.blocking() || self.file_pending() || self.ws.results.is_some(),
        )
    }

    fn workspace_button(
        &self,
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        click: impl Fn(&mut Manager, &mut Context<Self>) -> Feedback + 'static,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let hover = if primary { t.secondary } else { t.border };
        let generation = self.workspace_manager.generation();
        row()
            .id(id)
            .cursor_pointer()
            .flex_none()
            .min_h(px(25.))
            .px_2()
            .py_1()
            .rounded(px(t.radius.min(2.)))
            .border_1()
            .border_color(rgb(if primary { t.accent } else { t.border }))
            .bg(rgb(if primary { t.accent } else { t.raised }))
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if primary { t.bg } else { t.text }))
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.workspace_action_current(&generation) {
                    return;
                }
                window.focus(&this.panel_focus, cx);
                let manager = &mut this.workspace_manager;
                let reviewing = manager.reviewing();
                manager.feedback = click(manager, cx);
                if reviewing != manager.reviewing() {
                    this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                }
                if let Some(launcher) = manager.selected_launcher() {
                    this.workspace_apps.reconcile(launcher);
                }
                cx.notify();
            }))
    }

    // Keep the numbered identity outside the potentially truncated user text.
    fn workspace_label(&self, index: usize) -> Option<Div> {
        let name = self.workspace_manager.copies[index].display_name.as_ref()?;
        Some(div().max_w(px(150.)).truncate().child(format!(" · {name}")))
    }

    fn workspace_picker(&self, cx: &Context<Self>) -> Div {
        let manager = &self.workspace_manager;
        let t = &self.ws.theme;
        let select = |selection| {
            move |m: &mut Manager, _: &mut Context<Self>| {
                m.select(selection);
                Ok("")
            }
        };
        let mut picker = col()
            .flex_none()
            .gap_1()
            .child(tag("PRESETS", t.muted))
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .children(PRESETS.into_iter().enumerate().map(|(i, preset)| {
                        let choice = Selection::Preset(preset);
                        self.workspace_button(
                            cx,
                            ("workspace-preset", i),
                            preset.name(),
                            manager.selected == choice,
                            select(choice),
                        )
                    })),
            );
        if !manager.copies.is_empty() {
            picker = picker.child(tag("LOCAL COPIES", t.muted)).child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .children((0..manager.copies.len()).map(|i| {
                        let choice = Selection::Local(i);
                        self.workspace_button(
                            cx,
                            ("workspace-local", i),
                            manager.identity(i),
                            manager.selected == choice,
                            select(choice),
                        )
                        .children(self.workspace_label(i))
                    })),
            );
        }
        picker
    }

    fn workspace_preview(
        &self,
        shared: &SharedSuggestions,
        editable: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let mut theme = row()
            .flex_wrap()
            .gap_2()
            .child(tag("Suggested theme", t.text));
        if editable {
            for (i, candidate) in THEMES.into_iter().enumerate() {
                theme = theme.child(self.workspace_button(
                    cx,
                    ("workspace-theme", i),
                    theme_name(candidate),
                    shared.theme == candidate,
                    move |m, _| m.edit(|draft| draft.theme = candidate),
                ));
            }
        } else {
            theme = theme.child(tag(theme_name(shared.theme), t.accent));
        }
        let mut preview = col()
            .flex_none()
            .gap_1()
            .p_2()
            .bg(rgb(t.bg))
            .child(theme)
            .child(self.panel_note("Suggestions leave your desktop theme unchanged."));
        let layout = &shared.layout;
        let (compact, accent) = self.workspace_view();
        let count = layout.panels().count();
        for (i, &panel) in layout.panels().enumerate() {
            let primary = i < layout.primary.len();
            let mut slot = row()
                .gap_2()
                .flex_wrap()
                .px_2()
                .py_1()
                .bg(rgb(t.surface))
                .when(editable && compact, |s| s.py(px(0.)).gap_1())
                .when(editable, |s| s.border_l_2().border_color(rgb(accent)))
                .child(tag(if primary { "Primary" } else { "Secondary" }, t.muted))
                .child(tag(panel_name(panel), t.text))
                .child(div().flex_1());
            if editable && i > 0 {
                slot = slot.child(self.workspace_button(
                    cx,
                    ("workspace-up", i),
                    "Up",
                    false,
                    move |m, _| m.swap(i - 1),
                ));
            }
            if editable && i + 1 < count {
                slot = slot.child(self.workspace_button(
                    cx,
                    ("workspace-down", i),
                    "Down",
                    false,
                    move |m, _| m.swap(i),
                ));
            }
            preview = preview.child(slot);
        }
        let resources = shared
            .resources
            .iter()
            .map(|&topic| panel_name(help_panel(topic)))
            .collect::<Vec<_>>();
        let apps = layout
            .panels()
            .filter(|p| matches!(p, Panel::Application(_)))
            .copied()
            .map(panel_name)
            .collect::<Vec<_>>();
        let list = |items: Vec<&str>| {
            if items.is_empty() {
                "None".to_owned()
            } else {
                items.join(", ")
            }
        };
        preview = preview
            .child(self.panel_note(format!("Bundled help: {}", list(resources))))
            .child(self.panel_note(format!("Apps requiring a local decision: {}", list(apps))));
        if shared.permission_requests.is_empty() {
            preview = preview.child(self.panel_note("Shared permissions requested: None"));
        }
        for request in &shared.permission_requests {
            let app = panel_name(Panel::Application(request.application));
            let permission = match request.permission {
                Permission::EditSharedContent => "edit shared content",
            };
            preview = preview.child(tag(
                format!("{app} requests permission to {permission}. No grant issued."),
                t.warning,
            ));
        }
        preview
    }

    fn workspace_decisions(&self, launcher: &Launcher, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let mut decisions = col().flex_none().gap_1()
            .child(tag("LOCAL APP DECISIONS", t.accent))
            .child(self.panel_note("These choices only control local access. Apps stay closed and sharing stays off. Editing suggestions resets decisions."));
        for (i, entry) in launcher.entries().enumerate() {
            let (Panel::Application(app), Some(review)) = (entry.panel, entry.review) else {
                continue;
            };
            let status = match review {
                AppReview::Pending => "Pending",
                AppReview::Enabled => "Enabled locally",
                AppReview::Declined => "Declined",
            };
            let mut line = row()
                .gap_2()
                .flex_wrap()
                .child(tag(panel_name(entry.panel), t.text))
                .child(tag(status, t.secondary))
                .child(div().flex_1());
            for (id, label, choice) in [
                ("workspace-enable", "Enable locally", AppReview::Enabled),
                ("workspace-decline", "Decline", AppReview::Declined),
                ("workspace-reset", "Reset", AppReview::Pending),
            ] {
                if choice != review {
                    line = line.child(self.workspace_button(
                        cx,
                        (id, i),
                        label,
                        false,
                        move |m, _| m.decide(app, choice),
                    ));
                }
            }
            decisions = decisions.child(line);
        }
        decisions
    }

    fn workspace_option(&self, button: Stateful<Div>) -> Stateful<Div> {
        let accent = self.ws.theme.accent;
        button
            .min_h(px(32.))
            .text_size(px(13.))
            .tab_index(0)
            .tab_stop(true)
            .focus(move |s| s.border_color(rgb(accent)))
    }

    fn workspace_options(&self, shared: &SharedSuggestions, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let mut section = col()
            .flex_none()
            .gap_2()
            .child(tag("TEMPLATE OPTIONS · SUGGESTIONS ONLY", t.accent))
            .child(tag("NO GRANTS · Changes affect only this copy and its exports.", t.text))
            .child(self.panel_note("Each change closes the editor and resets all app decisions to Pending. Add any draft checklist item first."))
            .child(tag("Bundled help topics", t.text));
        let mut help = row().flex_wrap().gap_2();
        let mut any_help = false;
        for (i, topic) in HELP_TOPICS.into_iter().enumerate() {
            if !can_edit_help(shared, topic) {
                continue;
            }
            any_help = true;
            let action = if shared.resources.contains(&topic) {
                "Remove"
            } else {
                "Add"
            };
            let name = panel_name(help_panel(topic));
            help = help.child(self.workspace_option(self.workspace_button(
                cx,
                ("workspace-help", i),
                format!("{action} {name} help"),
                false,
                move |m, _| m.toggle_help(topic),
            )));
        }
        if !any_help {
            help = help.child(self.panel_note("No help topics are available for these panels."));
        }
        section = section
            .child(help)
            .child(tag("Optional requests to edit shared content", t.text));
        let mut requests = row().flex_wrap().gap_2();
        let mut any_app = false;
        for (i, &panel) in shared.layout.panels().enumerate() {
            let Panel::Application(app) = panel else {
                continue;
            };
            any_app = true;
            let action = if shared.permission_requests.contains(&edit_request(app)) {
                "Remove"
            } else {
                "Add"
            };
            let name = panel_name(panel);
            requests = requests.child(self.workspace_option(self.workspace_button(
                cx,
                ("workspace-request", i),
                format!("{action} {name} request"),
                false,
                move |m, _| m.toggle_request(app),
            )));
        }
        if !any_app {
            requests = requests
                .child(self.panel_note("This layout has no apps that can request permission."));
        }
        section = section.child(requests)
            .child(tag("Panels", t.text))
            .child(self.panel_note("Keep one or more primary panels. Removing a panel drops its help and request. Local app contents stay in this copy until exit."));
        for (i, panel) in PANELS.into_iter().enumerate() {
            let primary = shared.layout.primary.contains(&panel);
            let secondary = shared.layout.secondary.contains(&panel);
            let movable = !primary || shared.layout.primary.len() > 1;
            let mut line = row()
                .flex_wrap()
                .gap_1()
                .child(tag(panel_name(panel), t.text));
            for (id, label, destination, available) in [
                ("panel-primary", "To primary", Some(true), !primary),
                (
                    "panel-secondary",
                    "To secondary",
                    Some(false),
                    !secondary && movable,
                ),
                (
                    "panel-remove",
                    "Remove",
                    None,
                    (primary || secondary) && movable,
                ),
            ] {
                if available {
                    line = line.child(self.workspace_option(self.workspace_button(
                        cx,
                        (id, i),
                        label,
                        false,
                        move |m, _| m.set_panel(panel, destination),
                    )));
                }
            }
            section = section.child(line);
        }
        section
    }

    fn workspace_preferences(&self, launcher: &Launcher, cx: &Context<Self>) -> Div {
        let preferences = launcher.preferences();
        let mut choices = row().flex_wrap().gap_1();
        for (i, choice) in std::iter::once(None).chain(THEMES.map(Some)).enumerate() {
            choices = choices.child(self.workspace_option(self.workspace_button(
                cx,
                ("workspace-personal-theme", i),
                choice.map(theme_name).unwrap_or("Follow suggestion"),
                preferences.theme_override == choice,
                move |m, _| m.personalize(|p| p.theme_override = choice),
            )));
        }
        col().flex_none().gap_1()
            .child(tag("LOCAL VIEW · NEVER EXPORTED", self.ws.theme.accent))
            .child(self.panel_note("Style the panel list and offline apps for this copy. Protected saving remembers these choices."))
            .child(choices.child(self.workspace_option(self.workspace_button(
                cx, "workspace-compact", "Compact spacing", preferences.compact,
                |m, _| m.personalize(|p| p.compact = !p.compact),
            ))))
    }

    fn workspace_name_field(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let manager = &mut self.workspace_manager;
        if let Some(field) = &manager.name_input {
            return field.clone();
        }
        let mut previous = manager.copies[index]
            .display_name
            .clone()
            .unwrap_or_default();
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Optional name"));
        if !previous.is_empty() {
            field.update(cx, |s, cx| s.set_value(previous.clone(), window, cx));
        }
        let generation = manager.generation();
        cx.subscribe_in(&field, window, move |this, field, event, window, cx| {
            match event {
                InputEvent::Blur if this.focused_field == Some(field.entity_id()) => {
                    this.focused_field = None;
                }
                _ if !this.workspace_action_current(&generation) => return,
                InputEvent::Focus => this.focused_field = Some(field.entity_id()),
                InputEvent::PressEnter { .. } => {
                    window.focus(&this.panel_focus, cx);
                    this.workspace_manager.submit_name(cx);
                }
                InputEvent::Change => {
                    let value = field.read(cx).value();
                    if let Err(error) = check_name(&value) {
                        // Drop the rejected paste from the field's undo history, too.
                        field.update(cx, |s, cx| {
                            *s = InputState::new(window, cx).placeholder("Optional name");
                            s.set_value(previous.clone(), window, cx);
                            s.focus(window, cx);
                        });
                        this.workspace_manager.name_feedback = Err(error);
                    } else if previous != value[..] {
                        previous = value.to_string();
                        this.workspace_manager.name_feedback = Ok("");
                    }
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        manager.name_input = Some(field.clone());
        field
    }

    fn workspace_feedback(&self, feedback: Feedback) -> Option<Div> {
        match feedback {
            Ok("") => None,
            Ok(text) => Some(tag(text, self.ws.theme.secondary)),
            Err(text) => Some(tag(text, self.ws.theme.warning)),
        }
    }

    fn workspace_name_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = self.workspace_name_field(index, window, cx);
        let manager = &self.workspace_manager;
        let t = &self.ws.theme;
        let save = self.workspace_button(cx, "workspace-rename", "Save name", false, |m, cx| {
            m.submit_name(cx);
            Ok("")
        });
        col().flex_none().gap_2()
            .child(tag(format!("LOCAL NAME · {}", manager.identity(index)), t.accent))
            .child(self.panel_note(format!("This session only · Never exported · Up to {NAME_BYTES} UTF-8 bytes. Save a blank name to restore the default.")))
            .child(row().gap_2()
                .child(self.panel_input(&field).flex_1().min_w_0())
                .child(self.workspace_option(save)))
            .children(self.workspace_feedback(manager.name_feedback))
    }

    pub(super) fn workspace_manager_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.ws.theme;
        let manager = &self.workspace_manager;
        let mut panel = col()
            .flex_none()
            .gap_2()
            .children(self.workspace_feedback(manager.feedback));
        if let Some(template) = &manager.pending {
            return panel
                .child(tag("REVIEW WORKSPACE TEMPLATE", t.accent))
                .child(self.panel_note("Unsigned template. No permissions granted. Tab changes the selection; Enter or Space confirms it."))
                .child(self.workspace_preview(template.shared(), false, cx))
                .child(self.panel_note("Apply creates a new local copy with empty app data and pending decisions. Existing copies stay intact."))
                .child(row().gap_2().flex_wrap()
                    .child(self.workspace_button(cx, "workspace-cancel", "Decline import", !manager.focus_apply, |m, _| m.decline_import()))
                    .child(self.workspace_button(cx, "workspace-apply", "Apply as local copy", manager.focus_apply, |m, _| m.apply_import())));
        }

        panel = panel
            .children(self.workspace_room_link(cx))
            .child(self.workspace_picker(cx));
        let template = manager.selected_template();
        let mut actions = row().gap_2().flex_wrap();
        match manager.selected {
            Selection::Preset(preset) => {
                panel = panel.child(tag(format!("{} · Preview", preset.name()), t.accent));
                actions = actions.child(self.workspace_button(
                    cx,
                    "workspace-create",
                    "Make local copy",
                    true,
                    |m, _| m.copy_selected(),
                ));
            }
            Selection::Local(i) => {
                let local = &manager.copies[i];
                let revision = local.launcher.manifest().revision().get();
                panel = panel.child(
                    row()
                        .text_size(px(11.))
                        .text_color(rgb(t.accent))
                        .child(tag(
                            format!("{} · Revision {revision}", manager.identity(i)),
                            t.accent,
                        ))
                        .children(self.workspace_label(i)),
                );
                actions = actions.child(self.workspace_button(
                    cx,
                    "workspace-duplicate",
                    "Duplicate",
                    false,
                    |m, _| m.copy_selected(),
                ));
                if local.original != template {
                    actions = actions.child(self.workspace_button(
                        cx,
                        "workspace-revert",
                        "Revert suggestions",
                        false,
                        |m, _| m.revert(),
                    ));
                }
            }
        }
        panel = panel.child(actions);
        if self.rooms.definition_owner().is_some() && !self.file_pending() {
            panel = panel.child(self.protected_copy_controls(cx));
        }
        panel = panel.child(self.workspace_preview(
            template.shared(),
            manager.selected_launcher().is_some(),
            cx,
        ));
        if let Some(launcher) = manager.selected_launcher()
            && launcher.entries().any(|entry| entry.review.is_some())
        {
            panel = panel
                .child(self.workspace_decisions(launcher, cx))
                .child(self.workspace_apps_panel(cx));
        }
        if let Some(launcher) = manager.selected_launcher() {
            panel = panel
                .child(self.workspace_preferences(launcher, cx))
                .child(self.workspace_options(template.shared(), cx));
        }
        panel = panel.child(tag("TEMPLATE JSON", t.muted))
            .child(self.panel_note("Only suggestions and permission requests are exported. Clipboard history may keep a copy."))
            .child(row().gap_2().flex_wrap()
                .child(self.workspace_button(cx, "workspace-export", "Copy JSON to clipboard", false, |m, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(m.export()?));
                    Ok("Template JSON copied to the clipboard.")
                }))
                .child(self.workspace_button(cx, "workspace-import", "Review JSON from clipboard", false, |m, cx| {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    m.review_json(text.as_deref().unwrap_or_default().as_bytes())
                })));
        if let Selection::Local(index) = manager.selected {
            panel = panel.child(self.workspace_name_editor(index, window, cx));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppReview, Application, BundledTemplate, Manager, Overlay, Panel, Permission, Selection,
        SuggestedTheme, Template, Widget,
    };
    use iarsee_workspaces::{
        LaunchError, MAX_TEMPLATE_BYTES, PermissionRequest, Resource, Surface,
    };

    fn reviews(manager: &Manager) -> Vec<AppReview> {
        manager
            .selected_launcher()
            .unwrap()
            .entries()
            .filter_map(|entry| entry.review)
            .collect()
    }

    #[test]
    fn local_names_are_bounded_clearable_and_rejected_during_review() {
        let mut manager = Manager::new();
        assert!(manager.rename("Preset").is_err());
        manager.copy_selected().unwrap();
        let name = "文".repeat(super::NAME_BYTES / 3);
        manager.rename(&name).unwrap();
        let generation = manager.generation();
        assert!(manager.rename(&format!("{name}x")).is_err());
        for invalid in [
            "two\nlines",
            "\tleading",
            "bidi\u{202e}",
            "line\u{2028}break",
        ] {
            assert!(manager.rename(invalid).is_err());
        }
        assert!(manager.accepts(&generation, Some(Overlay::Workspaces), false));
        manager.review_file(manager.selected_template());
        assert!(manager.rename("Other").is_err());
        manager.decline_import().unwrap();
        assert_eq!(manager.copies[0].display_name.as_ref(), Some(&name));
        manager.rename("   ").unwrap();
        assert_eq!(manager.copies[0].display_name, None);
    }

    #[test]
    fn workspace_reviews_reset_keyboard_selection_to_decline() {
        let mut manager = Manager::new();
        manager.review_file(manager.selected_template());
        assert!(!manager.focus_apply);
        manager.focus_apply = true;
        manager.invalidate();
        assert!(manager.reviewing() && !manager.focus_apply);
        manager.focus_apply = true;
        manager.review_file(manager.selected_template());
        assert!(!manager.focus_apply);
        assert!(manager.copies.is_empty());
    }

    #[test]
    fn local_names_leave_identity_reviews_and_exports_unchanged() {
        let mut manager = Manager::new();
        manager.select(Selection::Preset(BundledTemplate::Friends));
        manager.copy_selected().unwrap();
        manager
            .decide(Application::Checklist, AppReview::Enabled)
            .unwrap();
        let generation = manager.generation();
        let launcher = manager.selected_launcher().unwrap();
        let id = launcher.manifest().id();
        let revision = launcher.manifest().revision();
        let exported = manager.export().unwrap();
        manager.rename("  Weekends  ").unwrap();
        assert!(!manager.accepts(&generation, Some(Overlay::Workspaces), false));
        assert_eq!(manager.identity(0), "Friends #1");
        assert_eq!(manager.copies[0].display_name.as_deref(), Some("Weekends"));
        assert_eq!(manager.export().unwrap(), exported);
        assert_eq!(reviews(&manager), [AppReview::Enabled]);
        let launcher = manager.selected_launcher().unwrap();
        assert_eq!(launcher.manifest().id(), id);
        assert_eq!(launcher.manifest().revision(), revision);

        manager.copy_selected().unwrap();
        assert_eq!(manager.copies[1].display_name, None);
        manager.rename("Weekends").unwrap();
        assert_eq!(manager.identity(1), "Friends #2");
        manager.review_json(exported.as_bytes()).unwrap();
        manager.apply_import().unwrap();
        assert_eq!(manager.identity(2), "Imported #3");
        assert_eq!(manager.copies[2].display_name, None);
        manager.select(Selection::Local(0));
        manager.rename("").unwrap();
        assert_eq!(manager.copies[1].display_name.as_deref(), Some("Weekends"));
        assert_eq!(manager.selected_launcher().unwrap().manifest().id(), id);
    }

    #[test]
    fn callbacks_require_a_visible_unblocked_panel_and_current_decision() {
        let mut manager = Manager::new();
        manager.select(Selection::Preset(BundledTemplate::Friends));
        manager.copy_selected().unwrap();
        let panel = Some(Overlay::Workspaces);
        let app = Application::Checklist;
        let pending = manager.generation();
        assert!(manager.accepts(&pending, panel, false));
        assert!(!manager.accepts(&pending, None, false));
        assert!(!manager.accepts(&pending, Some(Overlay::Pixels), false));
        assert!(!manager.accepts(&pending, panel, true));
        manager.decide(app, AppReview::Enabled).unwrap();
        assert!(!manager.accepts(&pending, panel, false));
        for decision in [AppReview::Pending, AppReview::Declined] {
            let enabled = manager.generation();
            manager.decide(app, decision).unwrap();
            assert!(!manager.accepts(&enabled, panel, false));
            manager.decide(app, AppReview::Enabled).unwrap();
            assert!(!manager.accepts(&enabled, panel, false));
        }
        let before_leave = manager.generation();
        manager.invalidate();
        assert!(!manager.accepts(&before_leave, panel, false));
    }

    #[test]
    fn equal_templates_do_not_revive_selection_or_review_callbacks() {
        let mut manager = Manager::new();
        let panel = Some(Overlay::Workspaces);
        manager.copy_selected().unwrap();
        let original = manager.selected_template();
        let first = manager.generation();
        manager.copy_selected().unwrap();
        assert!(!manager.accepts(&first, panel, false));
        let duplicate = manager.generation();
        manager.select(Selection::Local(0));
        assert!(!manager.accepts(&duplicate, panel, false));
        assert!(!manager.accepts(&first, panel, false));
        let before_edit = manager.generation();
        manager.swap(0).unwrap();
        assert!(!manager.accepts(&before_edit, panel, false));
        let edited = manager.generation();
        manager.revert().unwrap();
        assert_eq!(manager.selected_template(), original);
        assert!(!manager.accepts(&edited, panel, false));

        let before_review = manager.generation();
        manager.review_file(original.clone());
        assert!(!manager.accepts(&before_review, panel, false));
        assert!(manager.selected_launcher_mut().is_none());
        let file = manager.generation();
        manager.decline_import().unwrap();
        assert!(!manager.accepts(&file, panel, false));
        let declined = manager.generation();
        manager
            .review_json(&original.export_json().unwrap())
            .unwrap();
        assert!(!manager.accepts(&declined, panel, false));
        assert!(!manager.accepts(&file, panel, false));
        let clipboard = manager.generation();
        manager.apply_import().unwrap();
        assert!(!manager.accepts(&clipboard, panel, false));
    }

    #[test]
    fn template_options_require_a_local_copy_and_matching_panels() {
        let mut manager = Manager::new();
        manager.select(Selection::Preset(BundledTemplate::Friends));
        assert!(manager.toggle_help(Resource::ChatHelp).is_err());
        assert!(manager.toggle_request(Application::Checklist).is_err());
        manager.copy_selected().unwrap();
        let original = manager.selected_template();
        let generation = manager.generation();
        assert!(manager.toggle_help(Resource::PixelBoardHelp).is_err());
        assert!(manager.toggle_request(Application::PixelBoard).is_err());
        assert!(manager.accepts(&generation, Some(Overlay::Workspaces), false));
        assert_eq!(manager.selected_template(), original);

        let mut imported = original.shared().clone();
        imported.resources.push(Resource::PixelBoardHelp);
        let extra_help = Template::new(imported).unwrap();
        manager.review_file(extra_help.clone());
        assert!(manager.toggle_help(Resource::ChatHelp).is_err());
        assert!(manager.toggle_request(Application::Checklist).is_err());
        manager.apply_import().unwrap();
        manager.toggle_help(Resource::PixelBoardHelp).unwrap();
        assert_eq!(manager.selected_template(), original);
        assert!(manager.toggle_help(Resource::PixelBoardHelp).is_err());
        manager.revert().unwrap();
        assert_eq!(manager.selected_template(), extra_help);
    }

    #[test]
    fn help_and_request_edits_revoke_reviews_and_preserve_local_content() {
        let mut manager = Manager::new();
        let preset = BundledTemplate::CreativeStudio;
        manager.select(Selection::Preset(preset));
        manager.copy_selected().unwrap();
        let app = Application::Checklist;
        let panel = Panel::Application(app);
        manager.decide(app, AppReview::Enabled).unwrap();
        let launcher = manager.selected_launcher_mut().unwrap();
        let id = launcher.manifest().id();
        let Surface::Checklist(list) = launcher.launch(panel).unwrap() else {
            panic!()
        };
        list.set_item(0, "Private item", true).unwrap();

        for expected_requests in [1, 0] {
            manager.decide(app, AppReview::Enabled).unwrap();
            manager
                .decide(Application::PixelBoard, AppReview::Declined)
                .unwrap();
            let generation = manager.generation();
            manager.toggle_request(app).unwrap();
            assert_eq!(
                manager
                    .selected_template()
                    .shared()
                    .permission_requests
                    .len(),
                expected_requests
            );
            assert!(!manager.accepts(&generation, Some(Overlay::Workspaces), false));
            assert_eq!(reviews(&manager), [AppReview::Pending; 2]);
            assert!(matches!(
                manager.selected_launcher_mut().unwrap().launch(panel),
                Err(LaunchError::ReviewRequired)
            ));
        }
        manager.decide(app, AppReview::Enabled).unwrap();
        let generation = manager.generation();
        manager.toggle_help(Resource::ChatHelp).unwrap();
        assert!(!manager.accepts(&generation, Some(Overlay::Workspaces), false));
        assert_eq!(reviews(&manager), [AppReview::Pending; 2]);
        manager.decide(app, AppReview::Enabled).unwrap();
        manager.revert().unwrap();
        assert_eq!(reviews(&manager), [AppReview::Pending; 2]);
        assert_eq!(manager.selected_template(), preset.template());
        manager.decide(app, AppReview::Enabled).unwrap();
        let launcher = manager.selected_launcher_mut().unwrap();
        assert_eq!(launcher.manifest().id(), id);
        assert_eq!(launcher.manifest().revision().get(), 5);
        let Surface::Checklist(list) = launcher.launch(panel).unwrap() else {
            panic!()
        };
        assert_eq!(list.item(0), Some(("Private item", true)));
    }

    #[test]
    fn exported_options_round_trip_without_grants_and_revert_to_imported_values() {
        let mut manager = Manager::new();
        let preset = BundledTemplate::CreativeStudio;
        manager.select(Selection::Preset(preset));
        manager.copy_selected().unwrap();
        manager.toggle_help(Resource::ChecklistHelp).unwrap();
        manager.toggle_request(Application::Checklist).unwrap();
        manager.toggle_request(Application::PixelBoard).unwrap();
        manager
            .decide(Application::PixelBoard, AppReview::Enabled)
            .unwrap();
        let exported = manager.export().unwrap();
        let template = Template::import_json(exported.as_bytes()).unwrap();
        assert_eq!(
            template.shared().resources,
            [Resource::ChatHelp, Resource::PixelBoardHelp]
        );
        assert_eq!(
            template.shared().permission_requests,
            [
                PermissionRequest {
                    application: Application::Checklist,
                    permission: Permission::EditSharedContent
                },
                PermissionRequest {
                    application: Application::PixelBoard,
                    permission: Permission::EditSharedContent
                },
            ]
        );
        manager.review_json(exported.as_bytes()).unwrap();
        assert_eq!(manager.pending.as_ref(), Some(&template));
        manager.apply_import().unwrap();
        assert_eq!(manager.selected_template(), template);
        assert_eq!(reviews(&manager), [AppReview::Pending; 2]);
        manager.toggle_request(Application::Checklist).unwrap();
        manager.toggle_help(Resource::ChecklistHelp).unwrap();
        assert_eq!(
            manager.selected_template().shared().resources,
            preset.template().shared().resources
        );
        assert_eq!(
            manager.selected_template().shared().permission_requests,
            [template.shared().permission_requests[1]]
        );
        manager.revert().unwrap();
        assert_eq!(manager.export().unwrap(), exported);
        manager.select(Selection::Local(0));
        assert_eq!(reviews(&manager), [AppReview::Enabled, AppReview::Pending]);
        assert_eq!(manager.selected_template(), template);
    }

    #[test]
    fn edits_and_revert_are_local_and_reset_reviews() {
        let mut manager = Manager::new();
        let preset = BundledTemplate::CreativeStudio;
        manager.selected = Selection::Preset(preset);
        assert!(manager.swap(0).is_err());
        manager.copy_selected().unwrap();
        let id = manager.selected_launcher().unwrap().manifest().id();
        manager
            .decide(Application::PixelBoard, AppReview::Enabled)
            .unwrap();
        manager
            .decide(Application::Checklist, AppReview::Declined)
            .unwrap();
        assert_eq!(reviews(&manager), [AppReview::Enabled, AppReview::Declined]);
        manager.swap(1).unwrap();
        let edited = manager.selected_template();
        assert_eq!(
            edited.shared().layout.primary[1],
            Panel::Widget(Widget::ChannelList)
        );
        assert_eq!(
            edited.shared().layout.secondary[0],
            Panel::Application(Application::PixelBoard)
        );
        assert_eq!(reviews(&manager), [AppReview::Pending; 2]);
        manager
            .edit(|draft| draft.theme = SuggestedTheme::Terminal)
            .unwrap();
        assert_eq!(
            manager.selected_template().shared().theme,
            SuggestedTheme::Terminal
        );
        manager.revert().unwrap();
        assert_eq!(manager.selected_template(), preset.template());
        assert_eq!(manager.selected_launcher().unwrap().manifest().id(), id);
    }

    #[test]
    fn custom_panels_remove_dependent_suggestions_and_require_new_decisions() {
        let mut manager = Manager::new();
        manager.copy_selected().unwrap();
        let classic = manager.selected_template();
        assert!(manager.set_panel(Panel::Chat, None).is_err());
        assert_eq!(classic, manager.selected_template());
        let app = Application::Checklist;
        let panel = Panel::Application(app);
        manager.set_panel(panel, Some(true)).unwrap();
        manager.toggle_help(Resource::ChecklistHelp).unwrap();
        manager.toggle_request(app).unwrap();
        manager.decide(app, AppReview::Enabled).unwrap();
        manager.set_panel(panel, Some(false)).unwrap();
        assert_eq!(reviews(&manager), [AppReview::Pending]);
        assert_eq!(
            manager
                .selected_template()
                .shared()
                .permission_requests
                .len(),
            1
        );
        manager.set_panel(panel, None).unwrap();
        assert_eq!(manager.selected_template(), classic);
        manager.set_panel(panel, Some(true)).unwrap();
        assert_eq!(reviews(&manager), [AppReview::Pending]);
    }

    #[test]
    fn fresh_profile_and_protected_relaunch_get_separate_empty_launchers() {
        let app = Application::Checklist;
        let panel = Panel::Application(app);
        let mut creator = Manager::new();
        creator.select(Selection::Preset(BundledTemplate::CreativeStudio));
        creator.copy_selected().unwrap();
        creator.swap(0).unwrap();
        creator.toggle_request(app).unwrap();
        creator.rename("Private label").unwrap();
        creator.decide(app, AppReview::Enabled).unwrap();
        creator
            .decide(Application::PixelBoard, AppReview::Declined)
            .unwrap();
        let Surface::Checklist(list) = creator
            .selected_launcher_mut()
            .unwrap()
            .launch(panel)
            .unwrap()
        else {
            panic!()
        };
        list.set_item(0, "Private task", true).unwrap();
        let template = creator.selected_template();
        let id = creator.selected_launcher().unwrap().manifest().id();
        let approvals = reviews(&creator);
        let generation = creator.generation();
        creator
            .personalize(|p| {
                p.compact = true;
                p.theme_override = Some(SuggestedTheme::Terminal);
            })
            .unwrap();
        assert!(!creator.accepts(&generation, Some(Overlay::Workspaces), false));
        assert_eq!(reviews(&creator), approvals);
        let preferences = creator.selected_launcher().unwrap().preferences().clone();
        let json = creator.export().unwrap();
        assert_eq!(json.as_bytes(), template.export_json().unwrap());

        let mut recipient = Manager::new();
        recipient.review_json(json.as_bytes()).unwrap();
        assert!(recipient.selected_launcher().is_none());
        assert!(
            recipient
                .restore_protected(&template, preferences.clone())
                .is_err()
        );
        recipient.apply_import().unwrap();
        let imported = recipient.selected_launcher().unwrap();
        assert_eq!(
            imported.preferences(),
            &super::PersonalPreferences::default()
        );
        let imported_id = imported.manifest().id();

        let mut restarted = Manager::new();
        restarted
            .restore_protected(&template, preferences.clone())
            .unwrap();
        let restored = restarted.selected_launcher().unwrap();
        assert_eq!(restored.preferences(), &preferences);
        assert_eq!(restored.effective_theme(), SuggestedTheme::Terminal);
        assert_ne!(restored.manifest().id(), imported_id);
        for manager in [&mut recipient, &mut restarted] {
            assert_ne!(manager.selected_launcher().unwrap().manifest().id(), id);
            assert_eq!(manager.copies[0].display_name, None);
            assert_eq!(manager.export().unwrap(), json);
            assert_eq!(reviews(manager), [AppReview::Pending; 2]);
            assert!(matches!(
                manager.selected_launcher_mut().unwrap().launch(panel),
                Err(LaunchError::ReviewRequired)
            ));
            manager.decide(app, AppReview::Enabled).unwrap();
            let Surface::Checklist(list) = manager
                .selected_launcher_mut()
                .unwrap()
                .launch(panel)
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(list.item(0), None);
        }
    }

    #[test]
    fn duplicate_and_export_transfer_only_suggestions() {
        let mut manager = Manager::new();
        manager.selected = Selection::Preset(BundledTemplate::Friends);
        manager.copy_selected().unwrap();
        manager.swap(0).unwrap();
        let edited = manager.selected_template();
        manager
            .decide(Application::Checklist, AppReview::Enabled)
            .unwrap();
        manager
            .local_mut()
            .unwrap()
            .launcher
            .preferences_mut()
            .compact = true;
        let id = manager.selected_launcher().unwrap().manifest().id();
        assert_eq!(
            manager.export().unwrap().as_bytes(),
            edited.export_json().unwrap()
        );
        manager.copy_selected().unwrap();
        let duplicate = manager.selected_launcher().unwrap();
        assert_ne!(duplicate.manifest().id(), id);
        assert_eq!(duplicate.manifest().revision().get(), 1);
        assert!(!duplicate.preferences().compact);
        assert_eq!(reviews(&manager), [AppReview::Pending]);
        manager.swap(0).unwrap();
        manager.revert().unwrap();
        assert_eq!(manager.selected_template(), edited);
        manager.selected = Selection::Local(0);
        assert_eq!(reviews(&manager), [AppReview::Enabled]);
    }

    #[test]
    fn import_requires_current_review_and_preserves_the_previous_selection() {
        let mut manager = Manager::new();
        manager.copy_selected().unwrap();
        let original = manager.selected_template();
        let mut draft = BundledTemplate::Friends.template().shared().clone();
        draft.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        let requested = Template::new(draft).unwrap();
        let json = requested.export_json().unwrap();
        manager.review_json(&json).unwrap();
        assert_eq!(manager.selected_template(), original);
        manager.decline_import().unwrap();
        assert!(manager.apply_import().is_err());
        manager.review_json(&json).unwrap();
        let error = manager
            .review_json(br#"{"private":"never echo"}"#)
            .unwrap_err();
        assert!(!error.contains("never echo"));
        assert!(manager.apply_import().is_err());
        assert!(
            manager
                .review_json(&vec![b' '; MAX_TEMPLATE_BYTES + 1])
                .is_err()
        );
        assert_eq!(manager.copies.len(), 1);
        manager.review_json(&json).unwrap();
        manager.apply_import().unwrap();
        assert!(manager.apply_import().is_err());
        assert_eq!(manager.selected_template(), requested);
        assert_eq!(reviews(&manager), [AppReview::Pending]);
        assert_eq!(manager.copies[0].launcher.manifest().template(), original);
        assert_ne!(
            manager.copies[0].launcher.manifest().id(),
            manager.copies[1].launcher.manifest().id()
        );
    }
}
