//! Only basenames and bounded status history live here. The transport owns
//! file data, consent, queue slots and the final no-overwrite publication.
use super::{Action as ContactAction, *};
use crate::peers::{FileDirection, FilePhase, MAX_QUEUED_FILES};

#[derive(Clone, Copy)]
pub(in crate::ui) enum Action {
    Pause(OfferId),
    Resume(OfferId),
    Cancel(OfferId),
}

struct Item {
    id: OfferId,
    name: String,
    direction: FileDirection,
    phase: Option<FilePhase>,
    local_pause: bool,
    done: u64,
    total: Option<u64>,
}

impl Item {
    fn active(&self) -> bool {
        !matches!(
            self.phase,
            None | Some(FilePhase::Failed(_) | FilePhase::Cancelled)
        )
    }

    fn label(&self) -> String {
        match self.phase {
            None => "Complete",
            Some(FilePhase::Queued) => "Queued",
            Some(FilePhase::AwaitingConsent) => "Awaiting consent",
            Some(FilePhase::Transferring) => "In progress",
            Some(FilePhase::Paused) if self.local_pause => "Paused",
            Some(FilePhase::Paused) => "Paused by contact",
            Some(FilePhase::Finishing) => "Confirming save",
            Some(FilePhase::Cancelled) => "Cancelled",
            Some(FilePhase::Failed(error)) => return error.to_string(),
        }
        .into()
    }
}

#[derive(Default)]
pub(super) struct Transfers(VecDeque<Item>);

impl Transfers {
    pub(super) fn track(&mut self, id: OfferId, name: String, direction: FileDirection) {
        // Failed local paths can be retried independently of the wire quota.
        while self.0.len() >= 16 {
            let Some(i) = self.0.iter().position(|x| !x.active()) else {
                break;
            };
            self.0.remove(i);
        }
        self.0.push_back(Item {
            id,
            name,
            direction,
            phase: Some(FilePhase::Queued),
            local_pause: false,
            done: 0,
            total: None,
        });
    }

    pub(super) fn progress(
        &mut self,
        id: OfferId,
        phase: FilePhase,
        done: u64,
        total: Option<u64>,
    ) {
        if let Some(item) = self.0.iter_mut().find(|x| x.id == id) {
            item.phase = Some(phase);
            item.done = done;
            item.total = total;
        }
    }

    pub(super) fn finish(&mut self, id: OfferId) {
        if let Some(item) = self.0.iter_mut().find(|x| x.id == id) {
            item.phase = None;
            item.done = item.total.unwrap_or(item.done);
        }
    }

    pub(super) fn act(&mut self, action: Action, service: &PeerService) -> Result<String, String> {
        let id = match action {
            Action::Pause(i) | Action::Resume(i) | Action::Cancel(i) => i,
        };
        let item = self
            .0
            .iter_mut()
            .find(|x| x.id == id && x.active())
            .ok_or("That transfer ended.")?;
        match action {
            Action::Pause(_) => {
                service.pause_file(id).map_err(|e| e.to_string())?;
                item.local_pause = true;
            }
            Action::Resume(_) => {
                service.resume_file(id).map_err(|e| e.to_string())?;
                item.local_pause = false;
            }
            Action::Cancel(_) => service.cancel_file(id).map_err(|e| e.to_string())?,
        }
        Ok(String::new())
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1048576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.2} MiB", bytes as f64 / 1048576.),
    }
}

impl Iarsee {
    pub(super) fn transfers_panel(&self, live: bool, cx: &Context<Self>) -> Div {
        let p = &self.contacts;
        let t = &self.ws.theme;
        let panel = col().gap_2().flex_none();
        let button =
            |label, action, primary| self.panel_action(label, Choice::Peer(action), primary, cx);
        let help=self.panel_note("After a disconnect, pair with the same keys and re-offer the same file within 10 minutes. Keep iarsee open.");
        if !live {
            return panel.child(tag("FILE TRANSFERS  /  OFFLINE",t.secondary))
                .child(self.panel_note("Pair with a trusted contact to queue up to four files. Each file needs approval and a new destination."))
                .child(self.panel_note("16 MiB per file · 8 offers and 64 MiB per direction · 3 minutes per offer"))
                .child(help)
                .when_some(p.service.interrupted_bytes(),|s,bytes|s.child(row().gap_2()
                    .child(self.panel_note(format!("{} held in memory",size(bytes as u64))))
                    .child(button("Discard download",ContactAction::DiscardInterrupted,false))))
                .child(row().child(button("Pair a contact",ContactAction::Page(Page::Chat),true)));
        }
        let items = &p.transfers.0;
        let queued = items
            .iter()
            .filter(|x| x.active() && x.direction == FileDirection::Outgoing)
            .count();
        let panel = if let Some(o) = &p.incoming {
            panel
                .child(tag(format!("INCOMING  /  {} bytes", o.bytes), t.warning))
                .child(div().flex_none().child(o.name.clone()))
                .when(!o.accepting, |s| {
                    s.child(self.panel_field(
                        "Save to a new local file",
                        Some("Full path with filename"),
                        &p.path,
                    ))
                    .when(o.resume_bytes > 0, |s| {
                        s.child(self.panel_note(format!(
                            "{} available from the interrupted download.",
                            size(o.resume_bytes)
                        )))
                    })
                    .child(
                        row()
                            .gap_2()
                            .child(button("Decline", ContactAction::Decline(o.id), false))
                            .child(button(
                                if o.resume_bytes > 0 {
                                    "Start over"
                                } else {
                                    "Accept and save"
                                },
                                ContactAction::Accept(o.id, false),
                                o.resume_bytes == 0,
                            ))
                            .when(o.resume_bytes > 0, |r| {
                                r.child(button(
                                    "Accept and resume",
                                    ContactAction::Accept(o.id, true),
                                    true,
                                ))
                            }),
                    )
                })
        } else {
            panel
                .child(tag(
                    format!("OUTGOING  /  {queued} OF {MAX_QUEUED_FILES}  ·  16 MiB PER FILE"),
                    t.secondary,
                ))
                .when(queued < MAX_QUEUED_FILES, |s| {
                    s.child(
                        row()
                            .gap_2()
                            .child(col().flex_1().min_w_0().child(self.panel_field(
                                "Local file to share",
                                Some("Full path with filename"),
                                &p.path,
                            )))
                            .child(button("Queue file", ContactAction::Offer, true)),
                    )
                })
        };
        panel
            .when(items.is_empty(), |s| s.child(help))
            .when(!items.is_empty(), |s| {
                s.child(
                    col()
                        .id("transfer-list")
                        .flex_none()
                        .max_h(px(198.))
                        .gap_1()
                        .overflow_y_scroll()
                        .children(
                            items
                                .iter()
                                .filter(|i| i.active())
                                .chain(items.iter().rev().filter(|i| !i.active()))
                                .enumerate()
                                .map(|(i, item)| {
                                    let id = item.id;
                                    let ink = if item.direction == FileDirection::Outgoing {
                                        t.accent
                                    } else {
                                        t.secondary
                                    };
                                    let control =
                                        |key: &'static str, label: &'static str, action| {
                                            self.tap(
                                                (key, i),
                                                Choice::Peer(ContactAction::Transfer(action)),
                                                cx,
                                            )
                                            .flex_none()
                                            .px_2()
                                            .py_1()
                                            .bg(rgb(t.raised))
                                            .child(tag(label, t.text))
                                        };
                                    let mut info = col().flex_1().min_w_0().child(
                                        row()
                                            .gap_2()
                                            .child(tag(
                                                if item.direction == FileDirection::Outgoing {
                                                    "SEND"
                                                } else {
                                                    "GET"
                                                },
                                                ink,
                                            ))
                                            .child(
                                                self.panel_note(item.name.clone())
                                                    .truncate()
                                                    .text_color(rgb(t.text)),
                                            ),
                                    );
                                    if let Some(total) = item.total {
                                        let fraction = if total == 0 {
                                            f32::from(item.phase.is_none())
                                        } else {
                                            item.done as f32 / total as f32
                                        };
                                        info = info
                                            .child(self.panel_note(format!(
                                                "{} · {} / {}",
                                                item.label(),
                                                size(item.done),
                                                size(total)
                                            )))
                                            .child(div().h(px(3.)).bg(rgb(t.border)).child(
                                                div().h_full().w(relative(fraction)).bg(rgb(ink)),
                                            ));
                                    } else {
                                        info = info.child(self.panel_note(item.label()));
                                    }
                                    row()
                                        .flex_none()
                                        .p_2()
                                        .gap_1()
                                        .bg(rgb(t.bg))
                                        .child(info)
                                        .when(item.phase == Some(FilePhase::Transferring), |s| {
                                            s.child(control(
                                                "pause-file",
                                                "Pause",
                                                Action::Pause(id),
                                            ))
                                        })
                                        .when(
                                            item.phase == Some(FilePhase::Paused)
                                                && item.local_pause,
                                            |s| {
                                                s.child(control(
                                                    "resume-file",
                                                    "Resume",
                                                    Action::Resume(id),
                                                ))
                                            },
                                        )
                                        .when(
                                            item.active()
                                                && item.phase != Some(FilePhase::Finishing),
                                            |s| {
                                                s.child(control(
                                                    "cancel-file",
                                                    "Cancel",
                                                    Action::Cancel(id),
                                                ))
                                            },
                                        )
                                }),
                        ),
                )
                .child(self.panel_note(
                    "8 offers · 64 MiB each way · 3 minutes per offer, including pauses",
                ))
            })
    }
}
