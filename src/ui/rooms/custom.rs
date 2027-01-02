//! A reviewed layout changes only the local order and starting tab of a LAN room.
use iarsee_native::Panel;
use iarsee_workspaces::{Application, Launcher, Panel as WorkspacePanel, Template, WorkspaceId};

struct Selection {
    id: WorkspaceId,
    template: Template,
}

#[derive(Default)]
pub(in crate::ui) struct Custom {
    selected: Option<Selection>,
    // Some(None) restores the preset still held by Rooms. None means no undo.
    previous: Option<Option<Selection>>,
}

impl Custom {
    pub(in crate::ui) fn apply(&mut self, template: Template) -> Result<(), String> {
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
