//! Offline declarative projects. Only a reviewed fork gets an Editor; votes
//! and counters belong to one disposable Session and never enter a snapshot.
use super::*;
use iarsee_studio::{
    Action as Simulation, Control, Editor, MAX_PACKAGE_BYTES, Project, Session, bundled_project,
    decode, export,
};
use std::rc::Rc;

const MAX_SNAPSHOTS: usize = 16;
const MAX_FIELD_BYTES: usize = 160;

enum Document {
    Draft(Editor),
    ReadOnly(Project),
}

impl Document {
    fn project(&self) -> &Project {
        match self {
            Self::Draft(editor) => editor.project(),
            Self::ReadOnly(project) => project,
        }
    }
}

#[derive(Clone, Copy)]
enum Intent {
    New,
    Open,
    Remix,
}

struct Review {
    source: Project,
    intent: Intent,
    reviewed: usize,
}

impl Review {
    fn new(source: Project, intent: Intent) -> Result<Self, String> {
        // Also require the normalized, inspectable JSON to fit the package limit.
        export(&source)?;
        Ok(Self {
            source,
            intent,
            reviewed: 0,
        })
    }

    fn acknowledge(&mut self, index: usize) -> Result<(), String> {
        if index != self.reviewed || index >= self.source.lineage.len() {
            return Err("Review the current claim first.".into());
        }
        self.reviewed += 1;
        Ok(())
    }

    fn finish(&self) -> Result<Document, String> {
        let claims = &self.source.lineage;
        if self.reviewed != claims.len() {
            return Err("Review every claim before continuing.".into());
        }
        let editor = match self.intent {
            Intent::Open => return Ok(Document::ReadOnly(self.source.clone())),
            Intent::New => Editor::remix(
                &self.source,
                "Local creator",
                &claims[0].source,
                &claims[0].license,
            )?,
            Intent::Remix => {
                let mut accepted = claims[..self.reviewed].iter();
                Editor::reviewed_remix(&self.source, "Local creator", |claim| {
                    Ok(accepted.next() == Some(claim))
                })?
            }
        };
        Ok(Document::Draft(editor))
    }
}

struct Snapshot {
    name: String,
    project: Project,
}

#[derive(Clone, Copy)]
enum Field {
    Appearance,
    Label(usize),
    Step(usize),
    Choices(usize),
    Name,
}

enum Pane {
    Canvas,
    Review(Review),
    Form(Field),
    License,
    Inspect,
    Library,
}

#[derive(Clone)]
enum Op {
    New,
    Import,
    Inspect,
    Export,
    Remix,
    Acknowledge(usize),
    Finish,
    Back,
    Edit(Field),
    Apply,
    License,
    ConfirmCc0,
    Undo,
    Redo,
    Run,
    Simulate(Simulation),
    Save,
    Library,
    Reopen(usize),
}

impl Op {
    fn resets_lab(&self, pane: &Pane) -> bool {
        match self {
            Self::Apply => !matches!(pane, Pane::Form(Field::Name)),
            Self::Finish | Self::ConfirmCc0 | Self::Undo | Self::Redo => true,
            _ => false,
        }
    }
}

pub(super) struct Studio {
    pub(super) click_token: Rc<()>,
    document: Option<Document>,
    session: Option<Session>,
    pane: Pane,
    inputs: [Entity<InputState>; 8],
    snapshots: Vec<Snapshot>,
    slot: Option<usize>,
    status: Result<&'static str, String>,
}

impl Studio {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let inputs = std::array::from_fn(|_| {
            let input = cx.new(|cx| InputState::new(window, cx));
            cx.subscribe_in(&input, window, |this, field, event, window, cx| {
                if matches!(event, InputEvent::Change)
                    && this.studio_active()
                    && matches!(this.app_studio.pane, Pane::Form(_))
                    && field.read(cx).value().len() > MAX_FIELD_BYTES
                {
                    field.update(cx, |s, cx| *s = InputState::new(window, cx));
                    this.app_studio.status =
                        Err("Field cleared: use at most 160 UTF-8 bytes.".into());
                    cx.notify();
                }
            })
            .detach();
            input
        });
        Self {
            click_token: Rc::new(()),
            document: None,
            session: None,
            pane: Pane::Canvas,
            inputs,
            snapshots: Vec::new(),
            slot: None,
            status: Ok("Start with the bundled community poll or review a JSON package."),
        }
    }

    pub(super) fn current_project(&self) -> Option<&Project> {
        self.on_canvas().then(|| self.project().ok()).flatten()
    }

    pub(super) fn on_canvas(&self) -> bool {
        matches!(self.pane, Pane::Canvas)
    }

    pub(super) fn draft(&self) -> Option<&Project> {
        match &self.document {
            Some(Document::Draft(editor)) if self.on_canvas() => Some(editor.project()),
            _ => None,
        }
    }

    pub(super) fn resume(&mut self, project: Project) -> Result<(), String> {
        self.document = Some(Document::Draft(Editor::resume_local(project)?));
        self.click_token = Rc::new(());
        self.slot = None;
        self.session = None;
        self.pane = Pane::Canvas;
        self.status = Ok("Restored your local definition. Preview and undo history start empty.");
        Ok(())
    }

    pub(super) fn review_file(&mut self, project: Project) -> Result<(), String> {
        let result = self.begin_review(project, Intent::Open);
        self.status = result
            .clone()
            .map(|_| "Review all source claims before opening.");
        result
    }

    fn project(&self) -> Result<&Project, String> {
        self.document
            .as_ref()
            .map(Document::project)
            .ok_or_else(|| "Open a project first.".into())
    }

    fn editor(&mut self) -> Result<&mut Editor, String> {
        match &mut self.document {
            Some(Document::Draft(editor)) => Ok(editor),
            _ => Err("Remix this read-only project to edit it.".into()),
        }
    }

    fn begin_review(&mut self, source: Project, intent: Intent) -> Result<(), String> {
        self.pane = Pane::Review(Review::new(source, intent)?);
        self.click_token = Rc::new(());
        Ok(())
    }

    fn save(&mut self, name: Option<&str>) -> Result<(), String> {
        let project = self.project()?.clone();
        export(&project)?;
        if let Some(name) = name {
            let name = name.trim();
            if name.is_empty() || name.len() > 48 || name.chars().any(char::is_control) {
                return Err("Use a snapshot name of 1–48 UTF-8 bytes.".into());
            }
            if self.snapshots.iter().any(|s| s.name == name) {
                return Err("That name is taken. Choose another name.".into());
            }
            if self.snapshots.len() >= MAX_SNAPSHOTS {
                return Err(
                    "All 16 snapshot slots are full. Export JSON to keep another copy.".into(),
                );
            }
            self.snapshots.push(Snapshot {
                name: name.into(),
                project,
            });
            self.slot = Some(self.snapshots.len() - 1);
        } else {
            let slot = self.slot.ok_or("Choose Save As first.")?;
            self.snapshots[slot].project = project;
        }
        Ok(())
    }

    fn edit(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<(), String> {
        let p = self.project()?;
        let values = match field {
            Field::Appearance => vec![p.title.clone(), p.accent.clone()],
            Field::Label(i) => vec![p.controls[i].label().to_owned()],
            Field::Step(i) => match &p.controls[i] {
                Control::Counter { step, .. } => vec![step.to_string()],
                _ => return Err("Select a counter.".into()),
            },
            Field::Choices(i) => match &p.controls[i] {
                Control::Poll { options, .. } => options.clone(),
                _ => return Err("Select a poll.".into()),
            },
            Field::Name => vec![],
        };
        for (i, input) in self.inputs.iter().enumerate() {
            input.update(cx, |state, cx| {
                *state = InputState::new(window, cx);
                if let Some(value) = values.get(i) {
                    state.set_value(value.clone(), window, cx);
                }
                if i == 0 {
                    state.focus(window, cx);
                }
            });
        }
        self.pane = Pane::Form(field);
        Ok(())
    }

    fn apply(&mut self, cx: &Context<Iarsee>) -> Result<(), String> {
        let Pane::Form(field) = self.pane else {
            return Err("No field selected.".into());
        };
        let values: Vec<_> = self
            .inputs
            .iter()
            .map(|input| input.read(cx).value().to_string())
            .collect();
        if matches!(field, Field::Name) {
            return self.save(Some(&values[0]));
        }
        let editor = self.editor()?;
        match field {
            Field::Appearance => editor.set_appearance(&values[0], &values[1])?,
            Field::Label(i) => {
                let id = editor.project().controls[i].id().to_owned();
                editor.set_label(&id, &values[0])?;
            }
            Field::Step(i) => {
                let id = editor.project().controls[i].id().to_owned();
                let step = values[0]
                    .trim()
                    .parse()
                    .map_err(|_| "Enter a whole number from 1 to 100.")?;
                editor.set_counter_step(&id, step)?;
            }
            Field::Choices(i) => {
                let id = editor.project().controls[i].id().to_owned();
                let choices = values
                    .into_iter()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                editor.set_poll_options(&id, choices)?;
            }
            Field::Name => unreachable!(),
        }
        self.session = None;
        Ok(())
    }

    fn act(
        &mut self,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<&'static str, String> {
        match op {
            Op::New => self.begin_review(bundled_project(), Intent::New)?,
            Op::Import => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .ok_or("No clipboard text.")?;
                self.begin_review(decode(text.as_bytes())?, Intent::Open)?;
            }
            Op::Reopen(i) => {
                let source = self
                    .snapshots
                    .get(i)
                    .ok_or("Snapshot missing.")?
                    .project
                    .clone();
                self.begin_review(source, Intent::Open)?;
            }
            Op::Remix => self.begin_review(self.project()?.clone(), Intent::Remix)?,
            Op::Acknowledge(i) => {
                let Pane::Review(review) = &mut self.pane else {
                    return Err("No pending review.".into());
                };
                review.acknowledge(i)?;
            }
            Op::Finish => {
                let Pane::Review(review) = &self.pane else {
                    return Err("No pending review.".into());
                };
                self.document = Some(review.finish()?);
                self.slot = None;
                self.session = None;
                self.pane = Pane::Canvas;
                return Ok("Ready. Run starts a fresh synthetic session.");
            }
            Op::Back => self.pane = Pane::Canvas,
            Op::Inspect => self.pane = Pane::Inspect,
            Op::Export => {
                let text = String::from_utf8(export(self.project()?)?)
                    .map_err(|_| "Invalid JSON encoding.")?;
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                return Ok("Project JSON copied. Clipboard history may retain it.");
            }
            Op::Library => self.pane = Pane::Library,
            Op::Save if self.slot.is_some() => {
                self.save(None)?;
                return Ok("Snapshot updated in memory.");
            }
            Op::Save => self.edit(Field::Name, window, cx)?,
            Op::Edit(field) => self.edit(field, window, cx)?,
            Op::Apply => {
                let saving = matches!(self.pane, Pane::Form(Field::Name));
                self.apply(cx)?;
                self.pane = Pane::Canvas;
                return Ok(if saving {
                    "Snapshot saved in memory."
                } else {
                    "Applied. Run to test the new layout."
                });
            }
            Op::License => self.pane = Pane::License,
            Op::ConfirmCc0 | Op::Undo | Op::Redo => {
                match op {
                    Op::Undo => self.editor()?.undo()?,
                    Op::Redo => self.editor()?.redo()?,
                    _ if matches!(self.pane, Pane::License) => self.editor()?.offer_cc0(),
                    _ => return Err("Review the license first.".into()),
                }
                self.session = None;
                self.pane = Pane::Canvas;
                return Ok("Draft updated. Run starts from zero.");
            }
            Op::Run => {
                self.session = Some(Session::new(self.project()?)?);
                return Ok(
                    "Synthetic run · One vote per actor per poll. Voting again replaces that vote.",
                );
            }
            Op::Simulate(action) => {
                self.session
                    .as_mut()
                    .ok_or("Choose Run first.")?
                    .apply(action)?;
                return Ok("Synthetic run · Restart clears all votes and counters.");
            }
        }
        Ok("")
    }
}

fn apply_source_changed(editor: &mut Editor, base: &str, edited: &str) -> Result<bool, String> {
    let before = editor.project().clone();
    iarsee_studio::source_edit::apply_source(editor, base, edited)?;
    Ok(editor.project() != &before)
}

impl Iarsee {
    pub(super) fn studio_active(&self) -> bool {
        self.overlay == Some(Overlay::AppStudio) && !self.creator_storage.blocking()
    }

    // Studio and source buttons share a generation. A callback from an old
    // pane must never act on a new review, run, or even an identical reload.
    pub(super) fn take_studio_click(&mut self, token: &Rc<()>) -> bool {
        if !self.studio_active() || !Rc::ptr_eq(token, &self.app_studio.click_token) {
            return false;
        }
        self.app_studio.click_token = Rc::new(());
        true
    }

    pub(super) fn apply_project_source(
        &mut self,
        base: &str,
        edited: &str,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !apply_source_changed(self.app_studio.editor()?, base, edited)? {
            self.app_studio.status = Ok("Source unchanged.");
            return Ok(());
        }
        self.app_studio.session = None;
        self.simulation_lab = Default::default();
        self.app_studio.status = Ok("Source applied. Run again to test it.");
        Ok(())
    }

    pub(super) fn app_studio_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let on_click = |button: Stateful<Div>, op: Op| {
            let token = self.app_studio.click_token.clone();
            button.on_click(cx.listener(move |this, _, window, cx| {
                if !this.take_studio_click(&token) {
                    return;
                }
                let studio = &mut this.app_studio;
                let resets_lab = op.resets_lab(&studio.pane);
                studio.status = studio.act(op.clone(), window, cx);
                // A focused input leaving the tree can otherwise strand Escape
                // and the next command on a widget that is no longer visible.
                if !matches!(studio.pane, Pane::Form(_)) {
                    window.focus(&this.panel_focus, cx);
                }
                if studio.status.is_ok() && resets_lab {
                    this.simulation_lab = Default::default();
                    if matches!(op, Op::Finish) {
                        this.project_source = project_source::Source::new(window, cx);
                    }
                }
                if studio.status.is_err() || !matches!(op, Op::Simulate(_)) {
                    this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                }
                cx.notify();
            }))
        };
        Panel {
            ui: self,
            on_click: &on_click,
        }
        .render(cx)
    }
}

struct Panel<'a> {
    ui: &'a Iarsee,
    on_click: &'a dyn Fn(Stateful<Div>, Op) -> Stateful<Div>,
}

fn tools() -> Div {
    row().flex_none().flex_wrap().gap_1()
}

impl Panel<'_> {
    fn button(&self, label: &'static str, index: usize, op: Op) -> Stateful<Div> {
        let t = &self.ui.ws.theme;
        let hover = t.border;
        let primary = matches!(
            op,
            Op::New | Op::Run | Op::Finish | Op::Apply | Op::Acknowledge(_)
        );
        let button = row()
            .id((label, index))
            .flex_none()
            .cursor_pointer()
            .min_h(px(27.))
            .px_2()
            .border_1()
            .rounded(px(t.radius.min(2.)))
            .border_color(rgb(if primary { t.accent } else { t.border }))
            .bg(rgb(t.raised))
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(px(12.))
            .text_color(rgb(if primary { t.accent } else { t.text }))
            .child(label);
        (self.on_click)(button, op)
    }

    fn render(&self, cx: &Context<Iarsee>) -> Div {
        let t = &self.ui.ws.theme;
        let studio = &self.ui.app_studio;
        let back = || self.button("Back", 0, Op::Back);
        let body = match &studio.pane {
            Pane::Canvas => self.canvas(cx),
            Pane::Review(review) => self.review(review),
            Pane::Form(field) => self.form(*field),
            Pane::License => col().gap_2()
                .child(tag("YOUR CONTRIBUTION ONLY", t.warning))
                .child("Choose CC0-1.0 only if you own the rights and intend to dedicate your contribution to the public domain.")
                .child(self.ui.panel_note("Earlier claims stay unchanged. Undo cannot retract a copy you have already shared."))
                .child(tools().child(back()).child(self.button("Dedicate my contribution under CC0-1.0", 0, Op::ConfirmCc0))),
            Pane::Inspect => {
                let mut pane = col().gap_2().child(back());
                if let Ok(p) = studio.project() {
                    let report = studio.slot.and_then(|index|studio.snapshots.get(index))
                        .map_or_else(||iarsee_studio::review::inspect(p),|saved|iarsee_studio::review::compare(&saved.project,p));
                    if let Ok(text)=report {
                        pane=pane.child(Label::new(text).selectable(true));
                    }
                    pane = pane.child(self.ui.panel_note("Plain text includes all labels and unverified source claims. Clipboard history may keep a copy."))
                        .child(tools().child(self.button("Export JSON to clipboard", 0, Op::Export)))
                        .child(self.source(p));
                }
                pane
            }
            Pane::Library => col().gap_2()
                .child(tools().child(back()).child(tag(format!("SNAPSHOTS · {} / {MAX_SNAPSHOTS}", studio.snapshots.len()), t.secondary)))
                .child(self.ui.panel_note("Memory only. Snapshots reopen read-only after review. Export JSON before quitting."))
                .children(studio.snapshots.iter().enumerate().map(|(i, s)| {
                    row().gap_2()
                        .child(self.button("Review snapshot", i, Op::Reopen(i)))
                        .child(div().flex_1().min_w_0().child(format!("{:?} · {}", s.name, s.project.title)))
                })),
        };
        col()
            .flex_none()
            .gap_2()
            .text_size(px(13.))
            .child(tag(
                "OFFLINE  /  SYNTHETIC DATA  /  NO CAPABILITIES",
                t.muted,
            ))
            .child(match &studio.status {
                Err(message) => tag(format!("Check project · {message}"), t.danger),
                Ok(message) => tag(*message, t.secondary),
            })
            .child(body)
    }

    fn source(&self, project: &Project) -> Div {
        let t = &self.ui.ws.theme;
        let json = match export(project) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => return tag(error, t.danger),
        };
        col()
            .gap_1()
            .child(tag(
                format!(
                    "SOURCE · SCHEMA {} · {} / {MAX_PACKAGE_BYTES} BYTES",
                    project.version,
                    json.len()
                ),
                t.muted,
            ))
            .child(
                col()
                    .id("app-studio-source")
                    .h(px(200.))
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .p_2()
                    .bg(rgb(t.bg))
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .children(
                        json.lines()
                            .map(|line| div().flex_none().child(line.to_owned())),
                    ),
            )
    }

    fn review(&self, review: &Review) -> Div {
        let t = &self.ui.ws.theme;
        let p = &review.source;
        let (title, finish) = match review.intent {
            Intent::New => ("BUNDLED STARTER", "Create draft"),
            Intent::Open => ("PACKAGE REVIEW", "Open read-only"),
            Intent::Remix => ("DUPLICATE / REMIX", "Create remix"),
        };
        let opening = matches!(review.intent, Intent::Open);
        let mut pane = col().gap_2()
            .child(tools().child(self.button("Cancel", 0, Op::Back)).child(tag(title, t.accent)))
            .child(format!("{:?} · {} · revision {}", p.title, p.id, p.revision))
            .child(self.ui.panel_note("Claims are unverified. Check sources and terms independently. Review grants no permissions and starts no simulation."));
        if let Some(a) = p.lineage.get(review.reviewed) {
            let index = review.reviewed;
            pane = pane.child(
                col()
                    .gap_1()
                    .bg(rgb(t.bg))
                    .p_2()
                    .child(tag(
                        format!(
                            "CLAIM {} OF {} · {} · rev {}",
                            index + 1,
                            p.lineage.len(),
                            a.project,
                            a.revision
                        ),
                        t.warning,
                    ))
                    .children(
                        [
                            ("Author", &a.author),
                            ("Source", &a.source),
                            ("License", &a.license),
                        ]
                        .into_iter()
                        .map(|(label, value)| {
                            row()
                                .id((label, index))
                                .overflow_x_scroll()
                                .whitespace_nowrap()
                                .child(div().flex_none().child(format!("{label}: {value:?}")))
                        }),
                    ),
            );
            if !opening && a.license != "CC0-1.0" {
                pane = pane.child(tag(
                    "Remix requires CC0-1.0 on every contribution.",
                    t.warning,
                ));
            } else {
                let label = if opening {
                    "I reviewed this claim"
                } else {
                    "Accept source and CC0-1.0 for reuse"
                };
                pane = pane.child(tools().child(self.button(label, index, Op::Acknowledge(index))));
            }
        } else {
            if self.ui.app_studio.document.is_some() {
                pane = pane.child(tag(
                    "Continuing replaces the current project and discards unsaved edits and votes.",
                    t.warning,
                ));
            }
            pane = pane
                .child(self.ui.panel_note(if opening {
                    "All claims reviewed. Editing requires a separate remix review."
                } else {
                    "New identity · Local creator · New contribution license: Unspecified."
                }))
                .child(tools().child(self.button(finish, 0, Op::Finish)));
        }
        pane.child(self.source(p))
    }

    fn form(&self, field: Field) -> Div {
        let inputs = &self.ui.app_studio.inputs;
        let (title, hint) = match field {
            Field::Appearance => (
                "APP TITLE & ACCENT",
                "Use a title up to 160 bytes and a #RRGGBB color.",
            ),
            Field::Label(_) => ("LABEL / QUESTION", "Use up to 160 UTF-8 bytes."),
            Field::Step(_) => ("COUNTER STEP", "Whole number from 1 to 100."),
            Field::Choices(_) => (
                "POLL CHOICES",
                "Enter 2–8 distinct options, up to 160 bytes each. Blank rows are skipped.",
            ),
            Field::Name => (
                "SAVE AS",
                "Unique name up to 48 bytes. Memory only. Reopens read-only.",
            ),
        };
        let mut pane = col()
            .gap_2()
            .child(tag(title, self.ui.ws.theme.accent))
            .child(self.ui.panel_note(hint));
        match field {
            Field::Appearance => {
                pane = pane
                    .child(self.ui.panel_field("Title", None, &inputs[0]))
                    .child(self.ui.panel_field("Accent", None, &inputs[1]));
            }
            Field::Choices(_) => {
                pane = pane.children(inputs.iter().enumerate().map(|(i, input)| {
                    row()
                        .gap_2()
                        .child(tag((i + 1).to_string(), self.ui.ws.theme.muted))
                        .child(self.ui.panel_input(input).flex_1().min_w_0())
                }));
            }
            _ => pane = pane.child(self.ui.panel_input(&inputs[0])),
        }
        let label = if matches!(field, Field::Name) {
            "Save snapshot"
        } else {
            "Apply"
        };
        pane.child(
            tools()
                .child(self.button(label, 0, Op::Apply))
                .child(self.button("Cancel", 0, Op::Back)),
        )
    }

    fn canvas(&self, cx: &Context<Iarsee>) -> Div {
        let t = &self.ui.ws.theme;
        let studio = &self.ui.app_studio;
        let mut pane = col().gap_2().child(
            tools()
                .child(self.button("New from bundled poll", 0, Op::New))
                .child(self.button("Import clipboard JSON", 0, Op::Import))
                .child(self.button("Snapshots", 0, Op::Library)),
        );
        let Ok(p) = studio.project() else {
            return pane
                .child(tag("BUNDLED POLL PREVIEW", t.secondary))
                .child(self.preview(&bundled_project(), false, None))
                .child(self.ui.panel_note("Review a project before opening it. JSON limit: 32 KiB. Only text, counters and polls are supported."));
        };
        let editing = matches!(studio.document, Some(Document::Draft(_)));
        let run = if studio.session.is_some() {
            "Restart"
        } else {
            "Run"
        };
        let mut actions = tools().child(self.button(run, 0, Op::Run));
        if editing {
            actions = actions
                .child(self.button("Undo", 0, Op::Undo))
                .child(self.button("Redo", 0, Op::Redo));
        }
        actions = actions
            .child(self.button("Save", 0, Op::Save))
            .child(self.button("Save As", 0, Op::Edit(Field::Name)))
            .child(self.button("Inspect / Export", 0, Op::Inspect))
            .child(self.button("Duplicate / Remix", 0, Op::Remix));
        pane = pane.child(actions);
        if let Some(i) = studio.slot {
            let saved = &studio.snapshots[i];
            let status = if saved.project == *p {
                "saved"
            } else {
                "modified"
            };
            pane = pane.child(
                self.ui
                    .panel_note(format!("In memory · {:?} · {status}", saved.name)),
            );
        }
        pane = pane.child(self.preview(p, editing, studio.session.as_ref()));
        let license = &p.lineage.last().expect("validated project").license;
        let mut footer = tools()
            .child(tag(
                if editing { "DRAFT" } else { "READ-ONLY" },
                t.secondary,
            ))
            .child(self.ui.panel_note(format!(
                "{} · rev {} · license claim: {license:?}",
                p.id, p.revision
            )));
        if editing && license == "Unspecified" {
            footer = footer.child(self.button("Review CC0 offer", 0, Op::License));
        }
        pane.child(footer).child(self.ui.panel_note("Remix requires CC0-1.0 throughout the source history. Sessions stop after 100 actions."))
            .when(editing, |view|view.child(self.ui.project_source_panel(cx)))
            .child(self.ui.simulation_panel(p,cx))
    }

    fn preview(&self, p: &Project, editing: bool, session: Option<&Session>) -> Div {
        let t = &self.ui.ws.theme;
        let view = session.map(Session::view);
        let color = u32::from_str_radix(p.accent.trim_start_matches('#'), 16).unwrap_or(t.accent);
        let mut header = row()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.title.clone()),
            )
            .child(tag(p.accent.clone(), t.muted));
        if editing {
            header = header.child(self.button("Title & accent", 0, Op::Edit(Field::Appearance)));
        }
        col()
            .gap_2()
            .bg(rgb(t.bg))
            .p_2()
            .border_l_2()
            .border_color(rgb(color))
            .child(header)
            .children(p.controls.iter().enumerate().map(|(i, c)| {
                let value = view.as_ref().map(|v| v.controls[i].value.as_str());
                self.control(i, c, value, editing)
            }))
    }

    fn control(&self, i: usize, control: &Control, value: Option<&str>, editing: bool) -> Div {
        let t = &self.ui.ws.theme;
        let mut header = row()
            .gap_1()
            .child(div().flex_1().min_w_0().child(control.label().to_owned()));
        if editing {
            header = header.child(self.button("Edit label", i, Op::Edit(Field::Label(i))));
            header = match control {
                Control::Poll { .. } => {
                    header.child(self.button("Choices", i, Op::Edit(Field::Choices(i))))
                }
                Control::Counter { .. } => {
                    header.child(self.button("Step", i, Op::Edit(Field::Step(i))))
                }
                Control::Text { .. } => header,
            };
        }
        let mut card = col()
            .border_t_1()
            .border_color(rgb(t.border))
            .pt_2()
            .gap_1()
            .child(header);
        match control {
            Control::Text { .. } => {}
            Control::Counter { id, step, .. } => {
                let mut line = tools().child(tag(
                    format!("{}  ·  step +{step}", value.unwrap_or("0")),
                    t.secondary,
                ));
                if value.is_some() {
                    line = line.child(self.button(
                        "Increment",
                        i,
                        Op::Simulate(Simulation::Increment {
                            control: id.clone(),
                        }),
                    ));
                }
                card = card.child(line);
            }
            Control::Poll { id, options, .. } => {
                for (option, name) in options.iter().enumerate() {
                    let mut line = row()
                        .gap_1()
                        .child(dot(t.muted))
                        .child(div().flex_1().min_w_0().child(name.clone()));
                    if value.is_some() {
                        for (actor, label) in [("alice", "Vote as Alice"), ("bob", "Vote as Bob")] {
                            line = line.child(self.button(
                                label,
                                i * 8 + option,
                                Op::Simulate(Simulation::Vote {
                                    control: id.clone(),
                                    participant: actor.into(),
                                    option,
                                }),
                            ));
                        }
                    }
                    card = card.child(line);
                }
                if let Some(totals) = value {
                    card = card.child(tag(format!("Votes · {totals}"), t.secondary));
                }
            }
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Document, Field, Intent, Op, Pane, Review, apply_source_changed, bundled_project, decode,
        export,
    };

    #[test]
    fn saving_a_snapshot_preserves_the_lab() {
        assert!(!Op::Save.resets_lab(&Pane::Canvas));
        assert!(!Op::Apply.resets_lab(&Pane::Form(Field::Name)));
        assert!(Op::Apply.resets_lab(&Pane::Form(Field::Step(1))));
    }

    #[test]
    fn only_changed_source_restarts_simulations() {
        let mut review = Review::new(bundled_project(), Intent::New).unwrap();
        review.acknowledge(0).unwrap();
        let Document::Draft(mut editor) = review.finish().unwrap() else {
            panic!()
        };
        let base = iarsee_studio::source_edit::source_json(editor.project()).unwrap();
        assert!(!apply_source_changed(&mut editor, &base, &base).unwrap());
        assert!(!apply_source_changed(&mut editor, &base, &format!(" {base}")).unwrap());
        let edited = base.replace("Cheers", "Claps");
        assert!(apply_source_changed(&mut editor, &base, &edited).unwrap());
        assert!(apply_source_changed(&mut editor, &base, &base).is_err());
        editor.undo().unwrap();
        assert!(!apply_source_changed(&mut editor, &base, &base).unwrap());
        editor.redo().unwrap();
        assert_eq!(editor.project().controls[1].label(), "Claps");
    }

    #[test]
    fn opening_a_snapshot_never_authorizes_a_remix() {
        let mut starter = Review::new(bundled_project(), Intent::New).unwrap();
        assert!(starter.finish().is_err());
        starter.acknowledge(0).unwrap();
        let Document::Draft(mut draft) = starter.finish().unwrap() else {
            panic!()
        };
        draft.set_poll_title("poll", "Where?").unwrap();
        let source = decode(&export(draft.project()).unwrap()).unwrap();
        let mut received = Review::new(source.clone(), Intent::Open).unwrap();
        assert!(received.acknowledge(1).is_err());
        received.acknowledge(0).unwrap();
        assert!(received.acknowledge(0).is_err());
        assert!(received.finish().is_err());
        received.acknowledge(1).unwrap();
        let Document::ReadOnly(opened) = received.finish().unwrap() else {
            panic!()
        };
        assert_eq!(opened, source);
        let mut remix = Review::new(opened, Intent::Remix).unwrap();
        assert!(remix.finish().is_err());
        remix.acknowledge(0).unwrap();
        remix.acknowledge(1).unwrap();
        assert!(remix.finish().is_err(), "Unspecified blocks reuse");
    }

    #[test]
    fn duplicate_appends_a_fresh_unlicensed_identity_after_full_review() {
        let mut review = Review::new(bundled_project(), Intent::New).unwrap();
        review.acknowledge(0).unwrap();
        let Document::Draft(mut first) = review.finish().unwrap() else {
            panic!()
        };
        first.offer_cc0();
        let source = first.project();
        let mut remix = Review::new(source.clone(), Intent::Remix).unwrap();
        remix.acknowledge(0).unwrap();
        assert!(remix.finish().is_err());
        remix.acknowledge(1).unwrap();
        let Document::Draft(mut next) = remix.finish().unwrap() else {
            panic!()
        };
        assert_ne!(next.project().id, source.id);
        assert_eq!(next.project().parent.as_ref().unwrap().id, source.id);
        assert_eq!(&next.project().lineage[..2], &source.lineage);
        assert_eq!(next.project().lineage[2].license, "Unspecified");
        assert!(next.undo().is_err());
    }
}
