//! Local-only script editor and isolated debugger.
use super::*;
use crate::automation::ScriptDebug;
use gpui_kit::component::input::{Textarea, TextareaState};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Reset,
    Step,
    Run,
}

pub(super) struct Studio {
    editor: Entity<TextareaState>,
    debugger: Option<ScriptDebug>,
    source: String,
    status: String,
}

impl Studio {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).rows(7));
        editor.update(cx, |state, cx| {
            state.set_value("; Local-only example\nset %count 0\ninc %count\nif %count >= 1 then echo Count: %count", window, cx);
        });
        cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.studio.debugger = None;
                this.studio.status =
                    "Edited · Step or Dry run will start from the beginning.".into();
                cx.notify();
            }
        })
        .detach();
        Self {
            editor,
            debugger: None,
            source: String::new(),
            status: "Dry runs are isolated and never send IRC messages.".into(),
        }
    }
}

impl Iarsee {
    pub(super) fn open_studio(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub(super) fn studio_action(
        &mut self,
        action: Action,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.studio.editor.read(cx).value().to_string();
        if matches!(action, Action::Reset)
            || self.studio.debugger.is_none()
            || source != self.studio.source
        {
            self.studio.source = source.clone();
            match ScriptDebug::compile(&source) {
                Ok(debugger) => {
                    self.studio.debugger = Some(debugger);
                    self.studio.status = "Ready · isolated counters start at zero".into();
                }
                Err(error) => {
                    self.studio.debugger = None;
                    self.studio.status = error;
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(debugger) = &mut self.studio.debugger {
            match action {
                Action::Reset => {}
                Action::Step => {
                    debugger.step();
                }
                Action::Run => debugger.run(),
            }
            if debugger.finished() && !matches!(action, Action::Reset) {
                self.studio.status = "Finished · reset to run again".into();
            }
        }
        cx.notify();
    }

    pub(super) fn studio_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let source = self.studio.editor.read(cx).value();
        let button = |id, label, action| {
            self.tap_plain(id, Choice::Studio(action), cx)
                .px_3()
                .h(px(28.))
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.raised))
                .text_color(rgb(t.text))
                .child(label)
        };
        let preview = source
            .lines()
            .take(64)
            .enumerate()
            .map(|(index, line)| {
                let trimmed = line.trim();
                let keyword = trimmed
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                let color = if trimmed.starts_with(';') {
                    t.muted
                } else if matches!(
                    keyword,
                    "set" | "unset" | "inc" | "dec" | "if" | "notice" | "echo"
                ) {
                    t.accent
                } else {
                    t.text
                };
                let shown: String = line.chars().take(180).collect();
                div()
                    .text_color(rgb(color))
                    .child(format!("{:02}  {}", index + 1, shown))
            })
            .collect::<Vec<_>>();
        let trace = self
            .studio
            .debugger
            .as_ref()
            .map(|debugger| debugger.trace.clone())
            .unwrap_or_default();
        col()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .text_color(rgb(t.muted))
                    .child("One action per line. Start a comment with a semicolon."),
            )
            .child(Textarea::new(&self.studio.editor).h(px(116.)))
            .child(
                row()
                    .gap_2()
                    .child(button("studio-reset", "Reset", Action::Reset))
                    .child(button("studio-step", "Step", Action::Step))
                    .child(button("studio-run", "Dry run", Action::Run)),
            )
            .child(
                div()
                    .text_color(rgb(t.muted))
                    .child(self.studio.status.clone()),
            )
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(tag("SYNTAX PREVIEW", t.accent))
                            .child(
                                col()
                                    .id("studio-preview")
                                    .h(px(106.))
                                    .overflow_y_scroll()
                                    .bg(rgb(t.bg))
                                    .p_2()
                                    .children(preview),
                            ),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(tag("TRACE", t.secondary))
                            .child(
                                col()
                                    .id("studio-trace")
                                    .h(px(106.))
                                    .overflow_y_scroll()
                                    .bg(rgb(t.bg))
                                    .p_2()
                                    .when(trace.is_empty(), |c| {
                                        c.child(
                                            self.panel_note(
                                                "Choose Step to inspect the next action.",
                                            ),
                                        )
                                    })
                                    .children(
                                        trace.into_iter().map(|line| div().flex_none().child(line)),
                                    ),
                            ),
                    ),
            )
    }
}
