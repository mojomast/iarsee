//! One reviewed definition per tool and saved device. No startup vault access.
use super::*;
use crate::peers::identity::definitions::{self, Definition, Kind};
use std::sync::Arc;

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
    pub(super) fn blocking(&self) -> bool {
        self.busy || self.review.is_some()
    }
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
        Some(Definition::Workspace(t)) => format!(
            "{:?} · {} panels · {} permission requests",
            t.shared().theme,
            t.shared().layout.panels().count(),
            t.shared().permission_requests.len()
        ),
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
                Some(Definition::Workspace(
                    self.workspace_manager.selected_template(),
                )),
            )),
            _ => None,
        }
    }

    pub(super) fn definition_controls(&self, cx: &Context<Self>) -> Div {
        let state = &self.creator_storage;
        let Some((kind, _)) = self.definition_candidate() else {
            return col();
        };
        let button = |label: &'static str, op: Op| {
            let token = state.token.clone();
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
                    if !Arc::ptr_eq(&token, &this.creator_storage.token) {
                        return;
                    }
                    this.creator_storage.token = Arc::new(());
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
        if let Some(text) = &state.notice {
            panel = panel.child(self.panel_note(text.clone()));
        }
        if state.busy {
            return panel.child(self.panel_note(
                "Using protected storage. Closing ignores the result. A write may still finish.",
            ));
        }
        let Some(owner) = self.rooms.definition_owner() else {
            return panel.child(self.panel_note(
                "For encrypted local saving, first save or restore your device in LAN rooms.",
            ));
        };
        let Some(review) = &state.review else {
            return panel.child(row().child(button("Review protected copy…", Op::Read)))
                .child(self.panel_note("One definition per tool on this saved device. No votes, app contents or permissions."));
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
        if let Some(operation) = review.confirm {
            return panel.child(self.panel_note(match operation {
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
                        "Review template"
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
                (Op::Open, None) if kind == Kind::Workspace => Op::Open,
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
                    Definition::Workspace(t) => self.workspace_manager.review_file(t),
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
            if let Some((revision, previous, value)) = write {
                definitions::save(owner, kind, revision, previous, value)
                    .map(|revision| (revision, None))
            } else {
                definitions::load(owner, kind)
            }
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
                let mut state = Storage::default();
                if this.rooms.definition_owner() == Some(owner)
                    && this.definition_candidate() == Some((kind, candidate.clone()))
                {
                    match result {
                        Err(error) => state.notice = Some(error),
                        Ok((revision, _)) if writing => {
                            state.notice =
                                Some(format!("Protected storage updated · revision {revision}."))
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
                }
                this.creator_storage = state;
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}
