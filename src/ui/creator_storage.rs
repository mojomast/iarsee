//! One reviewed definition per tool and saved device. No startup vault access.
use super::*;
use crate::peers::identity::definitions::{
    self, Kind,
    workspace_copy::{self, Copy as WorkspaceCopy},
};
use iarsee_studio::{Project, review};
use iarsee_workspaces::{Application, Panel, Permission, Resource, Template, Widget};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Definition {
    Studio(Project),
    Workspace(WorkspaceCopy),
}

type Write = (u64, Option<Definition>, Option<Definition>);

fn transact(
    owner: [u8; 32],
    kind: Kind,
    write: Option<Write>,
) -> Result<(u64, Option<Definition>), String> {
    const WRONG: &str = "The reviewed definition belongs to a different tool.";
    match kind {
        Kind::Workspace => {
            let extract = |value| match value {
                None => Ok(None),
                Some(Definition::Workspace(c)) => Ok(Some(c)),
                _ => Err(WRONG),
            };
            let request = match write {
                None => None,
                Some((revision, previous, value)) => {
                    Some(((revision, extract(previous)?), extract(value)?))
                }
            };
            let (revision, copy) = workspace_copy::run(owner, request)?;
            Ok((revision, copy.map(Definition::Workspace)))
        }
        Kind::Studio => {
            let extract = |value| match value {
                None => Ok(None),
                Some(Definition::Studio(p)) => Ok(Some(definitions::Definition::Studio(p))),
                _ => Err(WRONG),
            };
            if let Some((revision, previous, value)) = write {
                return definitions::save(
                    owner,
                    kind,
                    revision,
                    extract(previous)?,
                    extract(value)?,
                )
                .map(|revision| (revision, None));
            }
            let (revision, value) = definitions::load(owner, kind)?;
            match value {
                None => Ok((revision, None)),
                Some(definitions::Definition::Studio(p)) => {
                    Ok((revision, Some(Definition::Studio(p))))
                }
                _ => Err(WRONG.into()),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Read,
    Open,
    Replace,
    Clear,
    Confirm,
    Cancel,
}

struct Review {
    owner: [u8; 32],
    kind: Kind,
    revision: u64,
    stored: Option<Definition>,
    candidate: Option<Definition>,
    confirm: Option<Op>,
}

#[derive(Default)]
pub(super) struct Storage {
    token: Arc<()>,
    busy: bool,
    review: Option<Review>,
    notice: Option<String>,
}

impl Storage {
    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(super) fn blocking(&self) -> bool {
        self.busy || self.review.is_some()
    }

    fn completed(
        owner: [u8; 32],
        kind: Kind,
        candidate: Option<Definition>,
        writing: bool,
        result: Result<(u64, Option<Definition>), String>,
    ) -> Self {
        let mut state = Self::default();
        match result {
            Err(error) => state.notice = Some(error),
            Ok((revision, _)) if writing => {
                state.notice = Some(format!("Protected storage updated · revision {revision}."))
            }
            Ok((revision, stored)) => {
                state.review = Some(Review {
                    owner,
                    kind,
                    revision,
                    stored,
                    candidate,
                    confirm: None,
                })
            }
        }
        state
    }
}

fn studio_details(
    stored: &Project,
    current: Option<&Project>,
    confirm: Option<Op>,
) -> Result<String, String> {
    let (heading, report) = match (current, confirm) {
        (None, _) | (_, Some(Op::Clear)) => ("Stored project", review::inspect(stored)?),
        (Some(active), Some(Op::Open)) => (
            "Current → Stored (resume)",
            review::compare(active, stored)?,
        ),
        (Some(active), _) => ("Stored → Current", review::compare(stored, active)?),
    };
    Ok(format!("{heading}\n{report}"))
}

impl Review {
    fn studio_report(&self, canvas: Option<&Project>) -> Result<Option<String>, String> {
        let candidate = match &self.candidate {
            Some(Definition::Studio(p)) => Some(p),
            _ => None,
        };
        match (&self.stored, candidate) {
            (Some(Definition::Studio(stored)), current) => {
                // A read-only canvas can be compared but cannot become a save candidate.
                studio_details(stored, current.or(canvas), self.confirm).map(Some)
            }
            (None, Some(p)) => Ok(Some(format!("Current project\n{}", review::inspect(p)?))),
            _ => Ok(None),
        }
    }
}

fn workspace_details(template: &Template) -> String {
    // Validated templates bound each region to eight panels, help to three
    // topics and permission requests to two. Preserve the order of each list.
    fn list(items: Vec<&str>) -> String {
        if items.is_empty() {
            "None".into()
        } else {
            items.join(", ")
        }
    }
    let panels = |region: &[Panel]| {
        list(
            region
                .iter()
                .map(|panel| match panel {
                    Panel::Chat => "Chat",
                    Panel::Widget(Widget::ChannelList) => "Channel list",
                    Panel::Widget(Widget::MemberList) => "Member list",
                    Panel::Application(Application::PixelBoard) => "Pixel Board",
                    Panel::Application(Application::Checklist) => "Checklist",
                })
                .collect(),
        )
    };
    let shared = template.shared();
    let help = shared.resources.iter().map(|resource| match resource {
        Resource::ChatHelp => "Chat",
        Resource::PixelBoardHelp => "Pixel Board",
        Resource::ChecklistHelp => "Checklist",
    });
    let requests = shared.permission_requests.iter().map(|request| {
        match (request.application, request.permission) {
            (Application::PixelBoard, Permission::EditSharedContent) => {
                "Pixel Board: edit shared content"
            }
            (Application::Checklist, Permission::EditSharedContent) => {
                "Checklist: edit shared content"
            }
        }
    });
    format!(
        "{:?} theme\nPrimary: {}\nSecondary: {}\nBundled help: {}\nPermission requests: {}",
        shared.theme,
        panels(&shared.layout.primary),
        panels(&shared.layout.secondary),
        list(help.collect()),
        list(requests.collect()),
    )
}

fn describe(value: Option<&Definition>) -> String {
    match value {
        None => "Empty".into(),
        Some(Definition::Studio(p)) => format!(
            "{:?} · {} controls · revision {}",
            p.title,
            p.controls.len(),
            p.revision
        ),
        Some(Definition::Workspace(copy)) => {
            let theme = copy
                .preferences
                .theme_override
                .map_or_else(|| "Follow suggestion".to_owned(), |t| format!("{t:?}"));
            let spacing = if copy.preferences.compact {
                "Compact"
            } else {
                "Standard"
            };
            format!(
                "{}\nLocal view: {theme} · {spacing} spacing",
                workspace_details(&copy.template)
            )
        }
    }
}

impl Iarsee {
    fn definition_candidate(&self) -> Option<(Kind, Option<Definition>)> {
        match self.overlay? {
            Overlay::AppStudio if self.app_studio.on_canvas() => Some((
                Kind::Studio,
                self.app_studio.draft().cloned().map(Definition::Studio),
            )),
            Overlay::Workspaces if !self.workspace_manager.reviewing() => Some((
                Kind::Workspace,
                Some(Definition::Workspace(WorkspaceCopy {
                    template: self.workspace_manager.selected_template(),
                    preferences: self
                        .workspace_manager
                        .selected_launcher()
                        .map(|launcher| launcher.preferences().clone())
                        .unwrap_or_default(),
                })),
            )),
            _ => None,
        }
    }

    pub(super) fn definition_controls(&self, cx: &Context<Self>) -> Div {
        // The manager places this beside the selected copy when a device is available.
        if self.overlay == Some(Overlay::Workspaces)
            && !self.creator_storage.blocking()
            && self.rooms.definition_owner().is_some()
        {
            return col();
        }
        self.protected_copy_controls(cx)
    }

    pub(super) fn protected_copy_controls(&self, cx: &Context<Self>) -> Div {
        let state = &self.creator_storage;
        let Some((kind, _)) = self.definition_candidate() else {
            return col();
        };
        let button = |label: &'static str, op: Op| {
            let token = state.token.clone();
            let workspace = self.workspace_manager.generation();
            let studio = self.app_studio.click_token.clone();
            let t = &self.ws.theme;
            row()
                .id(label)
                .cursor_pointer()
                .rounded(px(3.))
                .bg(rgb(t.raised))
                .px_2()
                .py_1()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.file_pending()
                        || this.ws.results.is_some()
                        || !Arc::ptr_eq(&token, &this.creator_storage.token)
                        || !Arc::ptr_eq(&workspace, &this.workspace_manager.generation())
                        || !std::rc::Rc::ptr_eq(&studio, &this.app_studio.click_token)
                    {
                        return;
                    }
                    this.creator_storage.token = Arc::new(());
                    if op == Op::Read {
                        this.workspace_manager.invalidate();
                        this.app_studio.click_token = std::rc::Rc::new(());
                        window.focus(&this.panel_focus, cx);
                    }
                    if let Err(error) = this.definition_action(op, window, cx) {
                        this.creator_storage = Storage {
                            notice: Some(error),
                            ..Default::default()
                        };
                    }
                    this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }))
        };
        let mut panel = col().gap_2().flex_none();
        if state.busy {
            return panel.child(self.panel_note(
                "Using protected storage. Closing ignores the result. A write may still finish.",
            ));
        }
        let Some(owner) = self.rooms.definition_owner() else {
            if state.review.is_some() {
                return panel.child(button("Device unavailable · Back", Op::Cancel));
            }
            return panel.child(self.panel_note(
                "For encrypted local saving, first save or restore your device in LAN rooms.",
            ));
        };
        let Some(review) = &state.review else {
            return panel.child(row().child(button("Review protected copy…", Op::Read)))
                .child(self.panel_note(if kind == Kind::Workspace {
                    "One encrypted template and local view. Restore your device after relaunch, then review here. Names, app data and approvals stay in this session."
                } else {
                    "One definition per tool on this saved device. No votes, app contents or permissions."
                }));
        };
        if owner != review.owner || kind != review.kind {
            return panel.child(button("Device changed · Back", Op::Cancel));
        }
        panel = panel
            .child(tag(
                format!("PROTECTED COPY · STORAGE REVISION {}", review.revision),
                self.ws.theme.secondary,
            ))
            .child(self.panel_note(format!("Stored: {}", describe(review.stored.as_ref()))));
        if let Some(candidate) = &review.candidate {
            panel = panel.child(self.panel_note(format!("Current: {}", describe(Some(candidate)))));
        }
        let row = row()
            .flex_wrap()
            .gap_2()
            .child(button("Cancel", Op::Cancel));
        match review.studio_report(self.app_studio.current_project()) {
            Ok(Some(report)) => panel = panel.child(Label::new(report).selectable(true)),
            Ok(None) => {}
            Err(_) => {
                return panel
                    .child(self.panel_note("Could not verify the project details. Review again."))
                    .child(row);
            }
        }
        if let Some(operation) = review.confirm {
            return panel.child(self.panel_note(match operation {
                Op::Open if kind == Kind::Workspace => "Restore the stored template and local view as a new copy? Apps start empty and pending. Existing copies stay intact.",
                Op::Replace if kind == Kind::Workspace => "Replace the protected slot with the current template and local view? No name, app contents or approvals will be saved.",
                Op::Open=>"Replace the active Studio project with the saved definition? Unsaved changes and preview state will be lost.",
                Op::Clear=>"Clear this protected copy? The key and empty record remain. Files and open work are unchanged.",
                _=>"Save the current definition in this slot? Any previous protected copy will be replaced.",
            })).child(row.child(button("Confirm",Op::Confirm)));
        }
        panel.child(
            row.when(review.stored.is_some(), |r| {
                r.child(button(
                    if kind == Kind::Studio {
                        "Resume project…"
                    } else {
                        "Restore as new copy…"
                    },
                    Op::Open,
                ))
                .child(button("Clear stored copy…", Op::Clear))
            })
            .when(
                review.candidate.is_some() && review.candidate != review.stored,
                |r| r.child(button("Save protected copy…", Op::Replace)),
            ),
        )
    }

    fn definition_action(
        &mut self,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (kind, candidate) = self
            .definition_candidate()
            .ok_or("Return to the project first.")?;
        let state = &mut self.creator_storage;
        if op == Op::Cancel {
            *state = Default::default();
            return Ok(());
        }
        let owner = self
            .rooms
            .definition_owner()
            .ok_or("Restore your saved device first.")?;
        let write = if op == Op::Read && !state.blocking() {
            None
        } else {
            let review = state
                .review
                .as_mut()
                .filter(|r| r.kind == kind && r.owner == owner && r.candidate == candidate)
                .ok_or("Selection changed. Review again.")?;
            let action = match (op, review.confirm) {
                (Op::Open | Op::Clear, None) if review.stored.is_some() => {
                    review.confirm = Some(op);
                    return Ok(());
                }
                (Op::Replace, None) if candidate.is_some() => {
                    review.confirm = Some(op);
                    return Ok(());
                }
                (Op::Confirm, Some(approved)) => approved,
                _ => return Err("Review the protected copy again.".into()),
            };
            if action == Op::Open {
                match review.stored.take().ok_or("No saved definition.")? {
                    Definition::Studio(p) => {
                        self.app_studio.resume(p)?;
                        self.project_source = project_source::Source::new(window, cx);
                        self.simulation_lab = Default::default();
                    }
                    Definition::Workspace(copy) => self
                        .workspace_manager
                        .restore_protected(&copy.template, copy.preferences)?,
                }
                *state = Default::default();
                return Ok(());
            }
            Some((
                review.revision,
                review.stored.take(),
                if action == Op::Clear {
                    None
                } else {
                    candidate.clone()
                },
            ))
        };
        let writing = write.is_some();
        let (start, gate) = tokio::sync::oneshot::channel::<()>();
        let worker = self.runtime.spawn_blocking(move || {
            gate.blocking_recv()
                .map_err(|_| "Storage request cancelled.".to_string())?;
            transact(owner, kind, write)
        });
        self.rooms
            .reserve_definition_job(owner, worker.abort_handle())?;
        start.send(()).map_err(|_| "Could not start storage.")?;
        *state = Storage {
            busy: true,
            ..Default::default()
        };
        let token = state.token.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let result = worker
                .await
                .unwrap_or_else(|_| Err("No storage result. Review again before retrying.".into()));
            Self::update_host(&weak, cx, |this, _, cx| {
                if !Arc::ptr_eq(&this.creator_storage.token, &token) {
                    return;
                }
                this.creator_storage = if this.rooms.definition_owner() == Some(owner)
                    && this.definition_candidate() == Some((kind, candidate.clone()))
                {
                    Storage::completed(owner, kind, candidate, writing, result)
                } else {
                    Storage::default()
                };
                this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Definition, Kind, Op, Storage, WorkspaceCopy, describe, studio_details};
    use iarsee_studio::{Control, bundled_project};
    use iarsee_workspaces::{
        Application, BundledTemplate, Permission, PermissionRequest, Template,
    };

    fn workspace(template: Template) -> Definition {
        Definition::Workspace(WorkspaceCopy {
            template,
            preferences: Default::default(),
        })
    }

    #[test]
    fn read_completion_keeps_the_exact_owner_revision_and_definitions_for_review() {
        let owner = [7; 32];
        let stored = Some(workspace(BundledTemplate::Classic.template()));
        let current = Some(workspace(BundledTemplate::Friends.template()));
        let state = Storage::completed(
            owner,
            Kind::Workspace,
            current.clone(),
            false,
            Ok((23, stored.clone())),
        );
        assert!(state.blocking());
        assert!(state.notice().is_none());
        let review = state.review.unwrap();
        assert_eq!(review.owner, owner);
        assert_eq!(review.revision, 23);
        assert_eq!(review.stored, stored);
        assert_eq!(review.candidate, current);
        assert!(review.confirm.is_none());
    }

    #[test]
    fn write_completion_exposes_the_outcome_and_retires_the_review() {
        let finish = |result| Storage::completed([1; 32], Kind::Studio, None, true, result);
        let conflict = finish(Err("Revision changed. Review again.".into()));
        assert_eq!(conflict.notice(), Some("Revision changed. Review again."));
        assert!(!conflict.blocking());
        let saved = finish(Ok((12, None)));
        assert!(saved.notice().unwrap().contains("revision 12"));
        assert!(!saved.blocking());
    }

    #[test]
    fn empty_and_cleared_slots_inspect_the_exact_draft_through_confirmation() {
        let mut draft = bundled_project();
        let Control::Poll { options, .. } = &mut draft.controls[2] else {
            panic!()
        };
        options[0] = "History".into();
        for revision in [0, 4] {
            let mut review = Storage::completed(
                [7; 32],
                Kind::Studio,
                Some(Definition::Studio(draft.clone())),
                false,
                Ok((revision, None)),
            )
            .review
            .unwrap();
            let report = review.studio_report(None).unwrap().unwrap();
            assert!(report.contains("option 1: \"History\""));
            assert!(report.contains("author: \"iarsee Studio contributors\""));
            assert!(report.contains("license: \"CC0-1.0\""));
            assert!(report.contains("source: \"bundled:community-poll-v1\""));
            review.confirm = Some(Op::Replace);
            assert_eq!(
                review
                    .studio_report(Some(&bundled_project()))
                    .unwrap()
                    .unwrap(),
                report
            );
            review.candidate = None;
            assert_eq!(review.studio_report(Some(&draft)).unwrap(), None);
        }
    }

    #[test]
    fn same_revision_poll_edits_compare_in_the_confirmed_direction() {
        let stored = bundled_project();
        let mut current = stored.clone();
        let Control::Poll { options, .. } = &mut current.controls[2] else {
            panic!("expected bundled poll");
        };
        options[0] = "History".into();
        let report = |op| studio_details(&stored, Some(&current), Some(op)).unwrap();
        let save = report(Op::Replace);
        assert!(save.contains("- option 1: \"Art\""));
        assert!(save.contains("+ option 1: \"History\""));
        let resume = report(Op::Open);
        assert!(resume.contains("- option 1: \"History\""));
        assert!(resume.contains("+ option 1: \"Art\""));
        let clear = report(Op::Clear);
        assert_eq!(clear, studio_details(&stored, None, None).unwrap());
        assert!(clear.contains("option 1: \"Art\""));
        assert!(!clear.contains("History"));
    }

    #[test]
    fn equal_workspace_counts_still_show_layout_help_and_permission_changes() {
        let mut shared = BundledTemplate::CreativeStudio.template().shared().clone();
        shared.permission_requests.push(PermissionRequest {
            application: Application::Checklist,
            permission: Permission::EditSharedContent,
        });
        let details = |s| describe(Some(&workspace(Template::new(s).unwrap())));
        let stored = details(shared.clone());
        shared.layout.primary.reverse();
        shared.resources.reverse();
        shared.permission_requests[0].application = Application::PixelBoard;
        let current = details(shared);
        assert!(stored.contains("Primary: Chat, Pixel Board"));
        assert!(current.contains("Primary: Pixel Board, Chat"));
        assert!(current.contains("Secondary: Channel list, Checklist"));
        assert!(stored.contains("Bundled help: Chat, Pixel Board, Checklist"));
        assert!(current.contains("Bundled help: Checklist, Pixel Board, Chat"));
        assert!(stored.contains("Permission requests: Checklist: edit shared content"));
        assert!(current.contains("Permission requests: Pixel Board: edit shared content"));
        assert!(current.contains("Local view: Follow suggestion · Standard spacing"));
    }
}
