//! Local room extensions. A reviewed layout changes only tab order and focus.
use super::{Iarsee, Overlay, Stage, col, row, tag};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, Stateful, StatefulInteractiveElement, Styled,
    prelude::FluentBuilder, px, rgb,
};
use iarsee_native::Panel;
use iarsee_workspaces::{Application, Launcher, Panel as WorkspacePanel, Template, WorkspaceId};

struct Selection {
    id: WorkspaceId,
    template: Template,
}

#[derive(Default)]
pub(in crate::ui) struct Custom {
    // Cleared with the other transient extensions on leave or interruption.
    pub(super) history: super::studio::HistoryState,
    selected: Option<Selection>,
    // Some(None) restores the preset still held by Rooms. None means no undo.
    previous: Option<Option<Selection>>,
}

impl Custom {
    pub(in crate::ui) fn apply(&mut self, template: Template) -> Result<(), String> {
        if self.template() == Some(&template) {
            return Ok(());
        }
        // Use the workspace import path for a fresh local identity. Retain no
        // launcher, app state, approvals or window placement in either slot.
        let local = Launcher::new(&template).map_err(|_| "Could not create a local workspace.")?;
        let id = local.manifest().id();
        if self
            .selected
            .as_ref()
            .is_some_and(|current| current.id == id)
        {
            return Err("Could not create a distinct local workspace.".into());
        }
        self.previous = Some(self.selected.replace(Selection { id, template }));
        Ok(())
    }

    pub(in crate::ui) fn restore(&mut self) -> bool {
        let Some(previous) = self.previous.take() else {
            return false;
        };
        self.selected = previous;
        true
    }

    pub(in crate::ui) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(in crate::ui) fn template(&self) -> Option<&Template> {
        self.selected.as_ref().map(|current| &current.template)
    }

    pub(in crate::ui) fn first(&self) -> Option<Panel> {
        let primary = &self.template()?.shared().layout.primary;
        primary.iter().find_map(room_tab).flatten()
    }

    pub(super) fn tabs(&self) -> [Option<Panel>; 3] {
        let mut tabs = [None, Some(Panel::Board), Some(Panel::List)];
        if let Some(template) = self.template() {
            // Stable sorting leaves unmentioned tabs accessible in default order.
            tabs.sort_by_key(|tab| {
                template
                    .shared()
                    .layout
                    .panels()
                    .filter_map(room_tab)
                    .position(|candidate| candidate == *tab)
                    .unwrap_or(usize::MAX)
            });
        }
        tabs
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Apply,
    Restore,
    Send,
    Review,
    Decline,
}

impl Iarsee {
    pub(in crate::ui) fn workspace_room_link(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let binding = self.rooms.service.session_binding()?;
        let generation = self.workspace_manager.generation();
        Some(
            row()
                .id("workspace-room")
                .cursor_pointer()
                .px_2()
                .py_1()
                .bg(rgb(self.ws.theme.raised))
                .child("Return to room · Review layout…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.rooms.service.session_binding() == Some(binding)
                        && this.workspace_action_current(&generation)
                        && !this.workspace_manager.reviewing()
                    {
                        this.open(Overlay::Rooms, window, cx);
                        this.rooms.workspace_open = true;
                        this.rooms.studio_open = false;
                        cx.notify();
                    }
                })),
        )
    }

    pub(super) fn custom_workspace_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let rooms = &self.rooms;
        let binding = rooms.service.session_binding();
        let current = self.workspace_manager.selected_template();
        let selected = rooms.custom.template();
        let button = |label: &'static str, choice: Choice| {
            let offered = rooms.suggestion.clone();
            let active = selected.cloned();
            let template = current.clone();
            let stage = std::mem::discriminant(&rooms.stage);
            let generation = self.workspace_manager.generation();
            let button = row()
                .id(label)
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(12.))
                .bg(rgb(t.raised))
                .child(label);
            self.inline_button(button, (label, 0), None, cx, move |this, window, cx| {
                    let rooms = &this.rooms;
                    if !this.room_visible() || !rooms.room_controls_visible()
                        || !rooms.workspace_open || rooms.retry_peer.is_some()
                        || stage != std::mem::discriminant(&rooms.stage)
                        || rooms.service.session_binding() != binding
                        || rooms.custom.template() != active.as_ref()
                        || rooms.suggestion != offered
                        || !std::sync::Arc::ptr_eq(&generation, &this.workspace_manager.generation())
                        || this.workspace_manager.selected_template() != template {
                        return;
                    }
                    if choice == Choice::Review {
                        if this.workspace_manager.reviewing() { return; }
                        if let Some(suggestion) = this.rooms.suggestion.take() {
                            this.workspace_manager.review_file(suggestion);
                            this.open(Overlay::Workspaces, window, cx);
                        }
                    } else {
                        let rooms = &mut this.rooms;
                        let result = match choice {
                            Choice::Apply => rooms.custom.apply(template.clone()).map(|_| "Local layout applied. App decisions are unchanged."),
                            Choice::Restore if rooms.custom.restore() => Ok("Previous layout restored."),
                            Choice::Send => {
                                let Some(peer) = binding else { return };
                                rooms.service.share_workspace(peer, &template).map(|_| "Workspace offer queued. Your peer decides whether to import it.")
                            }
                            Choice::Decline => {
                                rooms.suggestion = None;
                                Ok("Workspace declined.")
                            }
                            _ => return,
                        };
                        if result.is_ok() && matches!(choice, Choice::Apply | Choice::Restore) {
                            if matches!(rooms.stage, Stage::Chat(_)) {
                                rooms.apps.tab = rooms.initial_tab();
                            }
                            rooms.workspace_open = false;
                        }
                        rooms.status = Some(result.map(str::to_owned).unwrap_or_else(|e| e));
                        rooms.keyboard = Some(super::keys::Target::Button(super::Action::WorkspaceOptions));
                        this.dialog_scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
                        window.focus(&this.panel_focus, cx);
                    }
                    cx.notify();
                })
        };
        let preview = |template: &Template| {
            col().gap_1().children(
                iarsee_workspaces::resources::inspect(template)
                    .into_iter()
                    .map(|text| self.panel_note(text)),
            )
        };
        let mut pane = col().flex_none().gap_2();
        if let Some(suggestion) = &rooms.suggestion {
            pane = pane
                .child(tag("FROM YOUR PEER · NOT APPLIED", t.accent))
                .child(preview(suggestion))
                .child(
                    row()
                        .flex_wrap()
                        .gap_2()
                        .child(button("Decline workspace", Choice::Decline))
                        .when(!self.workspace_manager.reviewing(), |r| {
                            r.child(button("Review in Workspace Manager", Choice::Review))
                        }),
                );
        }
        if self.workspace_manager.reviewing() {
            return pane.child(self.panel_note("Finish the pending review in /workspaces first."));
        }
        pane.child(tag("SELECTED IN WORKSPACE MANAGER", t.accent))
            .child(preview(&current))
            .child(self.panel_note("Apply changes your starting tab and tab order only. Sharing sends the suggestions above, without names, messages, app contents or grants."))
            .child(row().flex_wrap().gap_2()
                .when(selected != Some(&current), |r| r.child(button("Apply tab layout", Choice::Apply)))
                .when(selected == Some(&current), |r| r.child(self.panel_note("Already applied.")))
                .when(rooms.custom.previous.is_some(), |r| r.child(button("Restore previous layout", Choice::Restore)))
                .when(binding.is_some(), |r| r.child(button("Share these suggestions", Choice::Send))))
    }
}

// Chat is a real tab (Action::Tab(None)); widgets have no LAN room tab.
fn room_tab(panel: &WorkspacePanel) -> Option<Option<Panel>> {
    match panel {
        WorkspacePanel::Chat => Some(None),
        WorkspacePanel::Application(Application::PixelBoard) => Some(Some(Panel::Board)),
        WorkspacePanel::Application(Application::Checklist) => Some(Some(Panel::List)),
        WorkspacePanel::Widget(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_workspaces::{BundledTemplate, Layout, Permission, PermissionRequest, Widget};

    const BOARD: WorkspacePanel = WorkspacePanel::Application(Application::PixelBoard);
    const LIST: WorkspacePanel = WorkspacePanel::Application(Application::Checklist);
    const MEMBERS: WorkspacePanel = WorkspacePanel::Widget(Widget::MemberList);

    fn layout(primary: Vec<WorkspacePanel>, secondary: Vec<WorkspacePanel>) -> Template {
        let mut draft = BundledTemplate::Classic.template().shared().clone();
        draft.layout = Layout { primary, secondary };
        Template::new(draft).unwrap()
    }

    #[test]
    fn primary_then_secondary_skips_widgets_and_preserves_chat_position() {
        let mut custom = Custom::default();
        custom
            .apply(layout(
                vec![MEMBERS, LIST],
                vec![BOARD, WorkspacePanel::Chat],
            ))
            .unwrap();
        assert_eq!(custom.first(), Some(Panel::List));
        assert_eq!(custom.tabs(), [Some(Panel::List), Some(Panel::Board), None]);

        custom
            .apply(layout(vec![WorkspacePanel::Chat, LIST], vec![BOARD]))
            .unwrap();
        assert_eq!(custom.first(), None);
        assert_eq!(custom.tabs(), [None, Some(Panel::List), Some(Panel::Board)]);
    }

    #[test]
    fn secondary_apps_do_not_take_focus_and_missing_tabs_remain_available() {
        let mut custom = Custom::default();
        let mut draft = layout(vec![MEMBERS], vec![LIST]).shared().clone();
        draft.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        let template = Template::new(draft).unwrap();
        custom.apply(template.clone()).unwrap();
        assert_eq!(custom.template(), Some(&template));
        assert_eq!(custom.first(), None);
        assert_eq!(custom.tabs(), [Some(Panel::List), None, Some(Panel::Board)]);
    }

    #[test]
    fn first_apply_can_restore_preset_and_default_order_once() {
        let mut custom = Custom::default();
        assert!(!custom.restore());
        custom.apply(layout(vec![BOARD], vec![])).unwrap();
        assert_eq!(custom.first(), Some(Panel::Board));
        assert!(custom.restore());
        assert_eq!(custom.template(), None);
        assert_eq!(custom.tabs(), [None, Some(Panel::Board), Some(Panel::List)]);
        assert!(!custom.restore());
    }

    #[test]
    fn restore_recovers_previous_selection_and_reset_forgets_both() {
        let mut custom = Custom::default();
        let original = layout(vec![LIST], vec![]);
        custom.apply(original.clone()).unwrap();
        let id = custom.selected.as_ref().unwrap().id;
        custom.apply(layout(vec![BOARD], vec![])).unwrap();
        assert_ne!(custom.selected.as_ref().unwrap().id, id);
        let active = custom.selected.as_ref().unwrap().id;
        custom.apply(layout(vec![BOARD], vec![])).unwrap();
        assert_eq!(custom.selected.as_ref().unwrap().id, active);
        assert!(custom.restore());
        assert_eq!(custom.template(), Some(&original));
        assert_eq!(custom.selected.as_ref().unwrap().id, id);
        assert!(!custom.restore());

        custom.apply(layout(vec![BOARD], vec![])).unwrap();
        custom.reset();
        assert!(!custom.restore());
        assert_eq!(custom.template(), None);
        assert_eq!(custom.first(), None);
    }
}
