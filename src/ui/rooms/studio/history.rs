//! Protected, manual checkpoints. Reading a checkpoint never starts pairing.
use super::*;
use crate::peers::identity::definitions::{History, load_history, save_history};
use iarsee_native::display_pin;
use std::sync::Arc;

mod restart;

#[derive(Default)]
pub(in crate::ui::rooms) struct HistoryState {
    token: Arc<()>,
    review: Option<Box<Review>>,
    busy: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    owner: [u8; 32],
    candidate: Option<History>,
    live: bool,
}

impl Scope {
    // Home has only a protected slot. Chat has an active instance. Only
    // the disconnected scope holds the interruption eligible for review.
    fn interrupted_history(&self) -> Option<&History> {
        self.candidate
            .as_ref()
            .filter(|h| !self.live && self.owner == h.local_pin)
    }
}

struct Review {
    scope: Scope,
    revision: u64,
    saved: Option<History>,
}

impl Review {
    fn current(&self, revision: u64, saved: Option<&History>) -> bool {
        self.scope.candidate.is_none()
            && self.revision == revision
            && self.saved.as_ref() == saved
            && saved.is_some_and(|h| h.local_pin == self.scope.owner)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Op {
    Read,
    Save,
    Clear,
    Pair,
    Inspect,
    Remix,
    Close,
}

fn matches_live(h: &History, snapshot: &StudioSnapshot) -> bool {
    snapshot.phase == Phase::Active
        && snapshot.project == h.project
        && snapshot.instance == h.instance
        && snapshot.digest == h.digest
        && snapshot.progress == h.edits.each_ref().map(|v| v.len() as u64)
        && h.review(h.local_pin)
            .is_ok_and(|view| live_view(snapshot) == Some(&view))
}

impl Rooms {
    pub(in crate::ui::rooms) fn forget_studio_review(&mut self) {
        self.custom.history = HistoryState::default();
    }

    fn history_scope(&self) -> Option<Scope> {
        let owner = self.definition_owner()?;
        if !self.room_controls_visible()
            || self.identity.recovery.is_some()
            || self.identity.busy().is_some()
            || self.retry_peer.is_some()
        {
            return None;
        }
        let live = matches!(self.stage, Stage::Chat(_));
        let candidate = match self.stage {
            Stage::Home
                if self.binding.is_none()
                    && self.service.session_binding().is_none()
                    && self.service.interrupted_binding().is_none() =>
            {
                None
            }
            Stage::Disconnected {
                reason: EndReason::Interrupted,
                reviewing: false,
                ..
            } => {
                let h = self.service.studio_history()?;
                if self.service.interrupted_binding() != Some(h.binding())
                    || self.binding != Some(copies::binding(h.binding()))
                {
                    return None;
                }
                h.review(owner).ok()?;
                Some(h)
            }
            Stage::Chat(_)
                if self.studio_open && !self.studio_pending && self.studio_pair_current() =>
            {
                let h = self.service.studio_history()?;
                if self.service.session_binding() != Some(h.binding())
                    || h.local_pin != owner
                    || !matches_live(&h, self.studio.as_ref()?)
                {
                    return None;
                }
                Some(h)
            }
            _ => return None,
        };
        Some(Scope {
            owner,
            candidate,
            live,
        })
    }

    fn prepare_studio_retry(
        &mut self,
        reviewed: Option<&History>,
        h: History,
    ) -> Result<(), String> {
        if !matches!(self.stage, Stage::Home)
            || self.binding.is_some()
            || self.definition_owner() != Some(h.local_pin)
        {
            return Err("Restore the matching saved device first.".into());
        }
        h.review(h.local_pin)?;
        let binding = h.binding();
        let reviewed = reviewed.ok_or("Review the saved Studio history again.")?;
        self.service.stage_studio_history(reviewed, h)?;
        if self.service.interrupted_binding() != Some(binding)
            || self.service.studio_history().as_ref() != Some(reviewed)
            || self.service.session_binding().is_some()
            || self.service.retry_attempts_left() == 0
        {
            self.service.leave();
            return Err("Could not prepare the reviewed pair. No access was granted.".into());
        }
        self.binding = Some(copies::binding(binding));
        self.stage = Stage::Disconnected {
            peer: "Saved Studio peer".into(),
            reason: EndReason::Interrupted,
            reviewing: false,
        };
        self.status = Some("Choose Host again or Join again. Compare both device fingerprints and use a fresh invitation. Sharing is off.".into());
        Ok(())
    }
}

impl Iarsee {
    pub(in crate::ui::rooms) fn studio_history_panel(&self, cx: &Context<Self>) -> Div {
        let panel = col().flex_none().gap_1();
        let Some(scope) = self.rooms.history_scope() else {
            return panel;
        };
        // A saved slot and the interrupted checkpoint are both local. Neither
        // can stand in for an independently recovered copy on the peer device.
        let panel = if let Some(h) = scope.interrupted_history() {
            let Ok(report) = self.rooms.service.review_studio_reconciliation(h, None) else {
                return panel.child(
                    self.panel_note("Studio history changed. Review the protected copy again."),
                );
            };
            if !report.peer_missing() || report.candidate().is_some() {
                return panel.child(self.panel_note("Studio could not verify the local history."));
            }
            panel
                .child(tag("STUDIO RECOVERY · SHARING OFF", self.ws.theme.accent))
                .child(self.panel_note(restart::counts(
                    report.authored_here.local_count,
                    report.authored_by_peer.local_count,
                )))
                .child(self.panel_note(restart::MISSING_PEER))
                .child(self.panel_note(restart::next_step(self.rooms.can_retry())))
        } else {
            panel
        };
        let state = &self.rooms.custom.history;
        if state.busy {
            return panel.child(self.panel_note("Waiting for protected Studio storage…"));
        }
        let review = state.review.as_deref().filter(|r| r.scope == scope);
        let button = |label: &'static str, op: Op| {
            let scope = scope.clone();
            let token = state.token.clone();
            let instance = scope
                .candidate
                .as_ref()
                .or_else(|| review.and_then(|r| r.saved.as_ref()))
                .map(|h| h.instance);
            let button = row()
                .id(label)
                .px_2()
                .py_1()
                .cursor_pointer()
                .bg(rgb(self.ws.theme.raised))
                .text_size(px(12.))
                .child(label);
            self.inline_button(button, (label, 0), instance, cx, move |this, window, cx| {
                if !this.room_visible()
                    || !Arc::ptr_eq(&token, &this.rooms.custom.history.token)
                    || this.rooms.history_scope().as_ref() != Some(&scope)
                {
                    return;
                }
                if let Err(e) = this.history_action(scope.clone(), op, window, cx) {
                    this.rooms.status = Some(e);
                }
                cx.notify();
            })
        };
        let Some(review) = review else {
            return panel.child(button(
                if scope.candidate.is_some() {
                    "Review saving Studio history…"
                } else {
                    "Review protected Studio history…"
                },
                Op::Read,
            ));
        };
        let panel = panel.child(tag("STUDIO HISTORY · INACTIVE", self.ws.theme.accent))
            .child(self.panel_note("The protected copy includes both devices’ edits, changed votes and possibly unconfirmed edits. No grants are saved. The App Studio draft is separate."))
            .when_some(review.saved.as_ref(), |p, h| p.child(self.history_summary("Saved", h)))
            .when_some(review.saved.as_ref().filter(|_| !scope.live), |p, h| {
                p.child(self.studio_definition(&h.project, None, cx))
            })
            .when(review.saved.is_none(), |p| p.child(self.panel_note("No protected Studio history yet.")))
            .when_some(scope.candidate.as_ref(), |p, h| p.child(self.history_summary("To save", h)));
        let mut actions = row()
            .flex_wrap()
            .gap_1()
            .child(button("Close history", Op::Close));
        if scope.candidate.is_some() {
            if review.saved != scope.candidate {
                actions = actions.child(button(
                    if review.saved.is_some() {
                        "Replace saved history"
                    } else {
                        "Save inactive history"
                    },
                    Op::Save,
                ));
            } else {
                actions = actions.child(self.panel_note("This exact history is saved."));
            }
        } else if let Some(h) = &review.saved {
            actions = actions
                .child(button("Review independent copy", Op::Inspect))
                .when(
                    iarsee_studio::Editor::check_remix(&h.project).is_ok(),
                    |a| a.child(button("Review independent remix", Op::Remix)),
                )
                .child(button("Prepare re-pairing", Op::Pair))
                .child(button("Delete saved history", Op::Clear));
        }
        panel.child(actions)
    }

    fn history_summary(&self, label: &str, h: &History) -> Div {
        let mut panel = col()
            .flex_none()
            .gap_1()
            .child(self.panel_note(format!(
                "{label} · {:?} · rev {} · instance {}",
                h.project.title,
                h.project.revision,
                instance_label(h.instance)
            )))
            .child(self.panel_note(format!("This device · {}", display_pin(h.local_pin))))
            .child(self.panel_note(format!("Peer · {}", display_pin(h.peer_pin))))
            .child(self.panel_note(format!("Prior room · {}", display_pin(h.room))))
            .child(self.panel_note(format!("Definition SHA-256 · {}", display_pin(h.digest))));
        if let Ok(view) = h.review(h.local_pin) {
            panel = panel
                .child(self.panel_note(restart::counts(
                    h.edits[h.local_actor].len(),
                    h.edits[1 - h.local_actor].len(),
                )))
                .children(
                    view.controls
                        .into_iter()
                        .map(|v| self.panel_note(format!("{:?} · {:?}", v.label, v.value))),
                );
        }
        panel
    }

    fn history_action(
        &mut self,
        scope: Scope,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let review = self
            .rooms
            .custom
            .history
            .review
            .take()
            .filter(|r| r.scope == scope);
        self.rooms.forget_studio_review();
        self.rooms.keyboard = None;
        window.focus(&self.panel_focus, cx);
        if op == Op::Close {
            return Ok(());
        }
        let owner = scope.owner;
        let pairing = review
            .as_ref()
            .filter(|_| op == Op::Pair)
            .and_then(|r| r.saved.clone());
        let candidate = scope.candidate.clone();
        let (start, gate) = tokio::sync::oneshot::channel::<()>();
        let worker = self.runtime.spawn_blocking(move || {
            gate.blocking_recv()
                .map_err(|_| "Studio history request cancelled.".to_string())?;
            if op == Op::Read {
                return load_history(owner);
            }
            let reviewed = review.ok_or("Review Studio history again.")?;
            if matches!(op, Op::Save | Op::Clear) {
                if (op == Op::Save) != candidate.is_some() {
                    return Err("Review the selected history again.".into());
                }
                return save_history(owner, reviewed.revision, reviewed.saved.as_ref(), candidate)
                    .map(|revision| (revision, None));
            }
            let (revision, saved) = load_history(owner)?;
            if !reviewed.current(revision, saved.as_ref()) {
                return Err("Studio history changed. Review it again.".into());
            }
            Ok((revision, saved))
        });
        self.rooms
            .identity
            .reserve_definition_job(worker.abort_handle())?;
        start
            .send(())
            .map_err(|_| "Could not open Studio history.")?;
        let token = self.rooms.custom.history.token.clone();
        self.rooms.custom.history.busy = true;
        self.rooms.status = Some(
            "Checking protected Studio history… A requested write may finish even if you leave."
                .into(),
        );
        cx.spawn_in(window, async move |weak, cx| {
            let result = worker.await.unwrap_or_else(|_| {
                Err("No storage result. Review the saved history again.".into())
            });
            Self::update_host(&weak, cx, |this, window, cx| {
                if !Arc::ptr_eq(&token, &this.rooms.custom.history.token) {
                    return;
                }
                this.rooms.forget_studio_review();
                if !this.room_visible() || this.rooms.history_scope().as_ref() != Some(&scope) {
                    this.rooms.status = Some(
                        "Studio context changed. Read the protected copy again to check it.".into(),
                    );
                    cx.notify();
                    return;
                }
                this.rooms.status = None;
                match result {
                    Err(e) => this.rooms.status = Some(e),
                    Ok((revision, saved)) if op == Op::Read => {
                        this.rooms.custom.history.review = Some(Box::new(Review {
                            scope,
                            revision,
                            saved,
                        }));
                    }
                    Ok(_) if op == Op::Save => {
                        this.rooms.status =
                            Some("Saved an inactive Studio history on this device.".into())
                    }
                    Ok(_) if op == Op::Clear => {
                        this.rooms.status =
                            Some("Deleted this device’s history. Other copies remain.".into())
                    }
                    Ok((_, Some(h))) if op == Op::Pair => {
                        if let Err(e) = this.rooms.prepare_studio_retry(pairing.as_ref(), h) {
                            this.rooms.status = Some(e);
                        }
                    }
                    Ok((_, Some(h))) if matches!(op, Op::Inspect | Op::Remix) => {
                        match this.app_studio.review_room(h.project, op == Op::Remix) {
                            Ok(()) => this.open(Overlay::AppStudio, window, cx),
                            Err(e) => this.rooms.status = Some(e),
                        }
                    }
                    _ => this.rooms.status = Some("Review the saved Studio history again.".into()),
                }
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
    use super::{
        Edit, History, Phase, Review, Scope, StudioSnapshot, matches_live, project_digest,
        valid_snapshot,
    };

    fn checkpoint() -> History {
        let project = iarsee_studio::bundled_project();
        History {
            digest: project_digest(&project).unwrap(),
            project,
            room: [4; 32],
            local_pin: [5; 32],
            peer_pin: [6; 32],
            instance: [7; 16],
            local_actor: 0,
            edits: [vec![Edit::Increment { control: 1 }], vec![]],
        }
    }

    #[test]
    fn only_matching_interrupted_history_is_shown_as_local_evidence() {
        let mut h = checkpoint();
        h.local_actor = 1;
        h.edits[1] = vec![
            Edit::Vote {
                control: 2,
                option: 0,
            },
            Edit::Vote {
                control: 2,
                option: 1,
            },
        ];
        let mut scope = Scope {
            owner: h.local_pin,
            candidate: Some(h.clone()),
            live: false,
        };
        let current = scope.interrupted_history().unwrap();
        let report = current.reconcile(scope.owner, None).unwrap();
        assert!(report.peer_missing());
        assert!(report.candidate().is_none());
        assert_eq!(report.authored_here.local_count, 2);
        assert_eq!(report.authored_by_peer.local_count, 1);
        assert_eq!(report.authored_by_peer.peer_count, None);
        scope.live = true;
        assert!(scope.interrupted_history().is_none());
        scope.live = false;
        scope.owner = h.peer_pin;
        assert!(scope.interrupted_history().is_none());
        scope.owner = h.local_pin;
        scope.candidate = None;
        assert!(scope.interrupted_history().is_none());
    }

    #[test]
    fn stale_restart_decisions_require_an_exact_second_read() {
        let saved = checkpoint();
        let review = Review {
            scope: Scope {
                owner: saved.local_pin,
                candidate: None,
                live: false,
            },
            revision: 7,
            saved: Some(saved.clone()),
        };
        assert!(review.current(7, Some(&saved)));
        assert!(!review.current(8, Some(&saved)));
        assert!(!review.current(7, None));
        for changed in [
            History {
                local_pin: [10; 32],
                ..saved.clone()
            },
            History {
                peer_pin: [11; 32],
                ..saved.clone()
            },
            History {
                room: [12; 32],
                ..saved.clone()
            },
            History {
                digest: [13; 32],
                ..saved.clone()
            },
            History {
                instance: [14; 16],
                ..saved.clone()
            },
            History {
                local_actor: 1,
                ..saved.clone()
            },
            History {
                edits: [vec![], vec![]],
                ..saved.clone()
            },
        ] {
            assert!(!review.current(7, Some(&changed)));
        }
    }

    #[test]
    fn active_checkpoint_must_match_displayed_package_instance_and_progress() {
        let h = checkpoint();
        let mut snapshot = StudioSnapshot {
            project: h.project.clone(),
            digest: h.digest,
            instance: h.instance,
            phase: Phase::Active,
            progress: [1, 0],
            view: Some(h.review(h.local_pin).unwrap()),
        };
        assert!(matches_live(&h, &snapshot));
        snapshot.progress = [0, 1];
        assert!(!matches_live(&h, &snapshot));
        snapshot.progress = [1, 0];
        snapshot.phase = Phase::Recovery;
        assert!(!matches_live(&h, &snapshot));
        snapshot.phase = Phase::Active;
        snapshot.instance = [9; 16];
        assert!(!matches_live(&h, &snapshot));
        snapshot.instance = h.instance;
        snapshot.project.title.push('!');
        assert!(!matches_live(&h, &snapshot));
        assert!(!valid_snapshot(&snapshot));
    }
}
