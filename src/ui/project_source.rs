//! Local JSON draft for the active Studio remix.
use super::*;
use gpui_kit::component::input::{Textarea, TextareaState};
use iarsee_studio::{MAX_PACKAGE_BYTES, source_edit::source_json};

const TERM_BYTES: usize = 160;
const PLACEHOLDERS: [&str; 2] = ["Find exact text", "Replace with"];

struct Draft {
    project_id: String,
    base: String,
    // Last accepted values let us reject an oversized edit without truncation.
    text: String,
    terms: [String; 2],
}

impl Draft {
    fn replace_all(&mut self) -> Result<(), &'static str> {
        let [find, replacement] = &self.terms;
        if find.is_empty() {
            return Err("Enter text to find.");
        }
        let count = self.text.matches(find.as_str()).count();
        if count == 0 {
            return Err("No matches in the draft.");
        }
        // Check the exact UTF-8 size before allocating the replacement.
        if self.text.len() - count * find.len() + count * replacement.len() > MAX_PACKAGE_BYTES {
            return Err("Replacement would exceed 32 KiB.");
        }
        self.text = self.text.replace(find.as_str(), replacement);
        Ok(())
    }
}

pub(super) struct Source {
    editor: Entity<TextareaState>,
    terms: [Entity<InputState>; 2],
    draft: Option<Draft>,
    notice: &'static str,
}

impl Source {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).rows(12));
        cx.subscribe_in(&editor, window, |this, field, event, window, cx| {
            if !matches!(event, InputEvent::Change)
                || !this.studio_active()
                || this.app_studio.draft().is_none()
                || this.project_source.editor.entity_id() != field.entity_id()
            {
                return;
            }
            let source = &mut this.project_source;
            let Some(draft) = &mut source.draft else {
                return;
            };
            let value = field.read(cx).value();
            if value.len() > MAX_PACKAGE_BYTES {
                field.update(cx, |state, cx| {
                    *state = TextareaState::new(window, cx).rows(12);
                    state.set_value(draft.text.clone(), window, cx);
                });
                source.notice = "Edit rejected. Source must fit in 32 KiB.";
            } else if draft.text != value[..] {
                draft.text = value.to_string();
                source.notice = "";
            }
            cx.notify();
        })
        .detach();

        let terms =
            PLACEHOLDERS.map(|hint| cx.new(|cx| InputState::new(window, cx).placeholder(hint)));
        for (index, term) in terms.iter().enumerate() {
            cx.subscribe_in(term, window, move |this, field, event, window, cx| {
                if !matches!(event, InputEvent::Change)
                    || !this.studio_active()
                    || this.app_studio.draft().is_none()
                    || this.project_source.terms[index].entity_id() != field.entity_id()
                {
                    return;
                }
                let source = &mut this.project_source;
                let Some(draft) = &mut source.draft else {
                    return;
                };
                let value = field.read(cx).value();
                let previous = &mut draft.terms[index];
                if value.len() > TERM_BYTES {
                    field.update(cx, |state, cx| {
                        *state = InputState::new(window, cx).placeholder(PLACEHOLDERS[index]);
                        state.set_value(previous.clone(), window, cx);
                    });
                    source.notice = "Find and replace fields allow 160 bytes each.";
                } else if *previous != value[..] {
                    *previous = value.to_string();
                    source.notice = "";
                }
                cx.notify();
            })
            .detach();
        }
        Self {
            editor,
            terms,
            draft: None,
            notice: "",
        }
    }

    // Reset widget undo state as well as the visible text between remixes.
    fn reset(&mut self, draft: Option<Draft>, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.draft = draft;
        self.notice = "";
        self.editor.update(cx, |state, cx| {
            *state = TextareaState::new(window, cx).rows(12);
            if let Some(draft) = &self.draft {
                state.set_value(draft.base.clone(), window, cx);
                state.focus(window, cx);
            }
        });
        for (field, hint) in self.terms.iter().zip(PLACEHOLDERS) {
            field.update(cx, |state, cx| {
                *state = InputState::new(window, cx).placeholder(hint);
            });
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Replace,
    Apply,
    Cancel,
}

impl Iarsee {
    fn source_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.app_studio.draft() else {
            return;
        };
        let source = &mut self.project_source;
        match action {
            Action::Open => match source_json(project) {
                Ok(base) => {
                    let draft = Draft {
                        project_id: project.id.clone(),
                        text: base.clone(),
                        base,
                        terms: Default::default(),
                    };
                    source.reset(Some(draft), window, cx);
                }
                Err(_) => source.notice = "Cannot open this project as JSON.",
            },
            Action::Cancel => {
                source.reset(None, window, cx);
                window.focus(&self.panel_focus, cx);
            }
            Action::Replace => {
                let Some(draft) = source.draft.as_mut().filter(|d| d.project_id == project.id)
                else {
                    return;
                };
                match draft.replace_all() {
                    Ok(()) => {
                        source.editor.update(cx, |state, cx| {
                            state.set_value(draft.text.clone(), window, cx);
                        });
                        source.notice = "";
                    }
                    Err(message) => source.notice = message,
                }
            }
            Action::Apply => {
                let Some(draft) = source.draft.as_ref().filter(|d| d.project_id == project.id)
                else {
                    return;
                };
                let value = source.editor.read(cx).value();
                if value.len() > MAX_PACKAGE_BYTES {
                    source.notice = "Source must fit in 32 KiB.";
                } else if !source_json(project).is_ok_and(|base| base == draft.base) {
                    source.notice = "The project changed. Cancel and reopen source.";
                } else {
                    let base = draft.base.clone();
                    let text = value.to_string();
                    match self.apply_project_source(&base, &text, window, cx) {
                        Ok(()) => {
                            self.project_source.reset(None, window, cx);
                            window.focus(&self.panel_focus, cx);
                        }
                        Err(_) => {
                            self.project_source.notice =
                                "Check the JSON, controls and read-only fields.";
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn project_source_panel(&self, cx: &Context<Self>) -> Div {
        let mut panel = col().flex_none().gap_2();
        if !self.studio_active() {
            return panel;
        }
        let Some(project) = self.app_studio.draft() else {
            return panel.child(self.panel_note("Open an editable remix to edit its JSON."));
        };
        let source = &self.project_source;
        let t = &self.ws.theme;
        let button = |id: &'static str, label: &'static str, action: Action| {
            let token = self.app_studio.click_token.clone();
            let primary = matches!(action, Action::Apply);
            let hover = if primary { t.secondary } else { t.border };
            row()
                .id(id)
                .cursor_pointer()
                .flex_none()
                .h(px(28.))
                .px_3()
                .rounded(px(2.))
                .text_size(px(12.))
                .bg(rgb(if primary { t.accent } else { t.raised }))
                .hover(move |s| s.bg(rgb(hover)))
                .text_color(rgb(if primary { t.bg } else { t.text }))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.take_studio_click(&token) {
                        this.source_action(action, window, cx);
                    }
                }))
        };
        if let Some(draft) = source.draft.as_ref().filter(|d| d.project_id == project.id) {
            panel =
                panel
                    .child(
                        row()
                            .justify_between()
                            .child(tag("PROJECT JSON", t.accent))
                            .child(self.panel_note(format!(
                                "{} / {MAX_PACKAGE_BYTES} bytes",
                                draft.text.len()
                            ))),
                    )
                    .child(self.panel_note(
                        "Keep IDs, version, revision, parent and attribution unchanged.",
                    ))
                    .child(Textarea::new(&source.editor).h(px(220.)))
                    .child(
                        row()
                            .gap_2()
                            .children(source.terms.iter().map(|field| {
                                div().flex_1().min_w_0().child(Input::new(field).small())
                            }))
                            .child(button("source-replace", "Replace all", Action::Replace)),
                    )
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(button("source-apply", "Apply all edits", Action::Apply))
                            .child(button("source-cancel", "Cancel", Action::Cancel))
                            .when(!draft.terms[0].is_empty(), |r| {
                                let matches = draft.text.matches(draft.terms[0].as_str()).count();
                                r.child(self.panel_note(format!("Matches: {matches}")))
                            }),
                    );
        } else {
            panel =
                panel.child(row().child(button("source-open", "Edit source JSON", Action::Open)));
        }
        panel.when(!source.notice.is_empty(), |p| {
            p.child(tag(source.notice, t.secondary))
        })
    }
}
