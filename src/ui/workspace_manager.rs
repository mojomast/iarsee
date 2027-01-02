//! Offline template editor. Only validated suggestions cross the clipboard boundary.
use super::*;
use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, Launcher, Panel, Permission, PermissionRequest,
    Resource, SharedSuggestions, Template, Theme as SuggestedTheme, Widget,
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
    original: Template,
    launcher: Launcher,
}

type Feedback = Result<&'static str, &'static str>;

pub(super) struct Manager {
    generation: Arc<()>,
    copies: Vec<Local>,
    selected: Selection,
    pending: Option<Template>,
    feedback: Feedback,
}

impl Manager {
    pub(super) fn new() -> Self {
        Self {
            generation: Arc::new(()),
            copies: Vec::new(),
            selected: Selection::Preset(BundledTemplate::Classic),
            pending: None,
            feedback: Ok(""),
        }
    }

    // Compare by pointer: equal templates can belong to different copies or reviews.
    pub(super) fn generation(&self) -> Arc<()> {
        self.generation.clone()
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = Arc::new(());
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

    // Copy names are always a fixed label and a slot number, even after repeated duplication.
    fn name(&self, index: usize) -> String {
        format!("{} #{}", self.copies[index].source, index + 1)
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
        self.copies.push(Local {
            source,
            original: launcher.manifest().template(),
            launcher,
        });
        self.select(Selection::Local(index));
        self.pending = None;
        Ok("New local copy. Each app starts pending.")
    }

    fn copy_selected(&mut self) -> Feedback {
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
    pub(super) fn workspace_action_current(&self, generation: &Arc<()>) -> bool {
        self.workspace_manager.accepts(
            generation,
            self.overlay,
            self.creator_storage.blocking() || self.ws.results.is_some(),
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
                manager.feedback = click(manager, cx);
                if let Some(launcher) = manager.selected_launcher() {
                    this.workspace_apps.reconcile(launcher);
                }
                cx.notify();
            }))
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
                            manager.name(i),
                            manager.selected == choice,
                            select(choice),
                        )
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
        let count = layout.panels().count();
        for (i, &panel) in layout.panels().enumerate() {
            let primary = i < layout.primary.len();
            let mut slot = row()
                .gap_2()
                .flex_wrap()
                .px_2()
                .py_1()
                .bg(rgb(t.surface))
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

    fn workspace_options(&self, shared: &SharedSuggestions, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let accent = t.accent;
        let option = |button: Stateful<Div>| {
            button
                .min_h(px(32.))
                .text_size(px(13.))
                .tab_index(0)
                .tab_stop(true)
                .focus(move |s| s.border_color(rgb(accent)))
        };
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
            help = help.child(option(self.workspace_button(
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
            requests = requests.child(option(self.workspace_button(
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
        section.child(requests)
    }

    pub(super) fn workspace_manager_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.ws.theme;
        let manager = &self.workspace_manager;
        let mut panel = col().flex_none().gap_2();
        match manager.feedback {
            Ok("") => {}
            Ok(text) => panel = panel.child(tag(text, t.secondary)),
            Err(text) => panel = panel.child(tag(text, t.warning)),
        }
        if let Some(template) = &manager.pending {
            return panel
                .child(tag("REVIEW WORKSPACE TEMPLATE", t.accent))
                .child(self.workspace_preview(template.shared(), false, cx))
                .child(self.panel_note("Apply creates a new local copy with empty app data and pending decisions. Existing copies stay intact."))
                .child(row().gap_2().flex_wrap()
                    .child(self.workspace_button(cx, "workspace-cancel", "Decline import", false, |m, _| m.decline_import()))
                    .child(self.workspace_button(cx, "workspace-apply", "Apply as local copy", true, |m, _| m.apply_import())));
        }

        panel = panel.child(self.workspace_picker(cx));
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
                panel = panel.child(tag(
                    format!("{} · Revision {revision}", manager.name(i)),
                    t.accent,
                ));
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
        panel = panel.child(actions).child(self.workspace_preview(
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
        if manager.selected_launcher().is_some() {
            panel = panel.child(self.workspace_options(template.shared(), cx));
        }
        panel.child(tag("TEMPLATE JSON", t.muted))
            .child(self.panel_note("Only suggestions and permission requests are exported. Clipboard history may keep a copy."))
            .child(row().gap_2().flex_wrap()
                .child(self.workspace_button(cx, "workspace-export", "Copy JSON to clipboard", false, |m, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(m.export()?));
                    Ok("Template JSON copied to the clipboard.")
                }))
                .child(self.workspace_button(cx, "workspace-import", "Review JSON from clipboard", false, |m, cx| {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    m.review_json(text.as_deref().unwrap_or_default().as_bytes())
                })))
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
