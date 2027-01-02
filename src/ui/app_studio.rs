//! Offline declarative projects. Only a reviewed fork gets an Editor; votes
//! and counters belong to one disposable Session and never enter a snapshot.
mod credentials;
mod edit;
mod provider;
mod suggestions;
use super::*;
use edit::{Document, Field, Form, Intent, Review, Values};
use iarsee_studio::{
    Action as Simulation, Control, Editor, MAX_PACKAGE_BYTES, Project, Session, bundled_project,
    compare::{Change, compare},
    decode,
    explorer::Explorer,
    export,
    source_edit::{preview_source, source_json},
};
use std::rc::Rc;

const MAX_SNAPSHOTS: usize = 16;
const MAX_FIELD_BYTES: usize = 160;
const MAX_CONTROLS: usize = 12;

struct Snapshot {
    name: String,
    project: Project,
}

fn snapshot_summary(
    current: &Project,
    saved: &Project,
) -> Result<(String, Option<&'static str>), String> {
    let diff = compare(current, saved)?;
    let mut parts = Vec::new();
    if !diff.controls.is_empty() {
        let (mut added, mut removed, mut moved, mut edited) = (0, 0, 0, 0);
        for change in &diff.controls {
            match change {
                Change::Added { .. } => added += 1,
                Change::Removed { .. } => removed += 1,
                Change::Moved { .. } => moved += 1,
                Change::Changed { .. } => edited += 1,
            }
        }
        let counts = [
            (added, "added"),
            (removed, "removed"),
            (moved, "moved"),
            (edited, "edited"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>();
        parts.push(format!("Controls: {}", counts.join(", ")));
    }
    if current.title != saved.title {
        parts.push("Title changed".into());
    }
    if current.accent != saved.accent {
        parts.push("Accent changed".into());
    }
    if current.id != saved.id || current.revision != saved.revision {
        parts.push(format!(
            "{} r{} → {} r{}",
            current.id, current.revision, saved.id, saved.revision
        ));
    }
    let warning = if diff.lineage.iter().any(|event| {
        matches!(event, Change::Changed { before, after } if before.license != after.license)
    }) {
        Some("License claims changed. Recheck attribution and terms.")
    } else if !diff.lineage.is_empty() || current.parent != saved.parent {
        Some("Attribution changed. Recheck sources and licenses.")
    } else {
        None
    };
    if parts.is_empty() {
        parts.push(
            if warning.is_some() {
                "Controls and appearance unchanged"
            } else {
                "No project changes"
            }
            .into(),
        );
    }
    Ok((parts.join(" · "), warning))
}

enum Pane {
    Canvas,
    Credentials,
    Suggestions(Box<suggestions::Session>),
    Explore,
    Compare(usize),
    SourcePreview {
        base: String,
        candidate: Box<Project>,
        buffer: Box<project_source::Source>,
    },
    Controls,
    Remove(usize),
    Review(Review),
    Form(Form),
    License,
    Inspect,
    Library,
}

#[derive(Clone, Copy)]
enum LayoutEdit {
    AddText,
    AddCounter,
    AddPoll,
    Up(usize),
    Down(usize),
    Remove(usize),
}

impl LayoutEdit {
    fn apply(self, editor: &mut Editor, pane: &Pane) -> Result<(), String> {
        let controls = &editor.project().controls;
        let next_id = |prefix: &str| {
            if controls.len() >= MAX_CONTROLS {
                return Err("A project can have at most 12 controls.");
            }
            (1..=MAX_CONTROLS)
                .map(|n| format!("{prefix}{n}"))
                .find(|id| controls.iter().all(|c| c.id() != id.as_str()))
                .ok_or("No available control ID.")
        };
        match (pane, self) {
            (Pane::Controls, Self::AddText) => editor.add_control(Control::Text {
                id: next_id("text")?,
                label: "Welcome!".into(),
            }),
            (Pane::Controls, Self::AddCounter) => editor.add_control(Control::Counter {
                id: next_id("counter")?,
                label: "Likes".into(),
                step: 1,
            }),
            (Pane::Controls, Self::AddPoll) => editor.add_control(Control::Poll {
                id: next_id("poll")?,
                label: "Will you join?".into(),
                options: vec!["Yes".into(), "No".into()],
            }),
            (Pane::Controls, Self::Up(i) | Self::Down(i)) => {
                let id = controls.get(i).ok_or("Control missing.")?.id().to_owned();
                // The editor takes a one-based destination.
                let position = match self {
                    Self::Up(_) if i > 0 => i,
                    Self::Down(_) if i + 1 < controls.len() => i + 2,
                    _ => return Err("Cannot move past the end of the layout.".into()),
                };
                editor.move_control(&id, position)
            }
            (Pane::Remove(pending), Self::Remove(i)) if *pending == i => {
                if controls.len() <= 1 {
                    return Err("Keep at least one control.".into());
                }
                let id = controls.get(i).ok_or("Control missing.")?.id().to_owned();
                editor.remove_control(&id)
            }
            _ => Err("Review the current layout first.".into()),
        }
    }
}

#[derive(Clone)]
enum Op {
    New,
    Credentials,
    Suggest(suggestions::Action),
    Explore,
    Compare(usize),
    ConfirmSource,
    Import,
    Inspect,
    Export,
    Remix,
    Acknowledge(usize),
    PreviousClaim(usize),
    Finish,
    Back,
    Controls,
    ReviewRemoval(usize),
    Layout(LayoutEdit),
    Edit(Field),
    Preview,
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
    fn snapshot_tab_stop(&self, pane: &Pane) -> bool {
        match pane {
            Pane::Canvas | Pane::Controls | Pane::Remove(_) | Pane::License => true,
            Pane::Library => matches!(self, Self::Back | Self::Reopen(_) | Self::Compare(_)),
            Pane::Credentials => matches!(self, Self::Back),
            Pane::Suggestions(_)
            | Pane::Explore
            | Pane::Compare(_)
            | Pane::SourcePreview { .. }
            | Pane::Inspect
            | Pane::Form(_) => true,
            Pane::Review(_) => {
                matches!(
                    self,
                    Self::Back | Self::PreviousClaim(_) | Self::Acknowledge(_) | Self::Finish
                )
            }
        }
    }

    fn edits_draft(&self, pane: &Pane) -> bool {
        match self {
            Self::Apply => matches!(pane, Pane::Form(form) if !matches!(form.field, Field::Name)),
            Self::Layout(_) | Self::ConfirmCc0 | Self::ConfirmSource | Self::Undo | Self::Redo => {
                true
            }
            _ => false,
        }
    }
}

pub(super) struct Studio {
    credentials: credentials::Settings,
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
                    && matches!(this.app_studio.pane, Pane::Form(_) | Pane::Explore)
                {
                    if let Pane::Form(form) = &mut this.app_studio.pane
                        && form.invalidate()
                    {
                        this.app_studio.click_token = Rc::new(());
                        this.app_studio.status =
                            Ok("Values changed. Preview again before applying.");
                        cx.notify();
                    }
                    if field.read(cx).value().len() > MAX_FIELD_BYTES {
                        field.update(cx, |s, cx| *s = InputState::new(window, cx));
                        this.app_studio.status =
                            Err("Field cleared: use at most 160 UTF-8 bytes.".into());
                        cx.notify();
                    } else if matches!(this.app_studio.pane, Pane::Explore) {
                        cx.notify();
                    }
                }
            })
            .detach();
            input
        });
        Self {
            credentials: Default::default(),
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

    pub(super) fn review_room(&mut self, project: Project, remix: bool) -> Result<(), String> {
        if !self.on_canvas() {
            return Err("Finish the current Studio review or edit first.".into());
        }
        self.begin_review(
            project,
            if remix {
                Intent::RoomRemix
            } else {
                Intent::Open
            },
        )?;
        self.status = Ok(
            "Room copy · Check attribution. Opening replaces the current canvas. Cancel to keep it.",
        );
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
        if matches!(intent, Intent::Remix | Intent::RoomRemix | Intent::New) {
            Editor::check_remix(&source)?;
        }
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
        let document = self.document.as_ref().ok_or("Open a project first.")?;
        let form = Form::new(field, document)?;
        let p = document.project();
        if let Field::Label(i) | Field::Step(i) | Field::Choices(i) = field
            && i >= p.controls.len()
        {
            return Err("Control missing.".into());
        }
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
        self.pane = Pane::Form(form);
        Ok(())
    }

    fn values(&self, cx: &Context<Iarsee>) -> Result<Values, String> {
        let mut values = Values::default();
        for (value, input) in values.iter_mut().zip(&self.inputs) {
            let text = input.read(cx).value();
            if text.len() > MAX_FIELD_BYTES {
                return Err("Use at most 160 UTF-8 bytes per field.".into());
            }
            *value = text.to_string();
        }
        Ok(values)
    }

    fn act(
        &mut self,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<&'static str, String> {
        match op {
            Op::Credentials | Op::Suggest(_) => return Err("Reopen provider settings.".into()),
            Op::New => self.begin_review(bundled_project(), Intent::New)?,
            Op::Explore => {
                self.project()?;
                self.inputs[0].update(cx, |state, cx| {
                    *state =
                        InputState::new(window, cx).placeholder("Find an ID, label or poll choice");
                    state.focus(window, cx);
                });
                self.pane = Pane::Explore;
            }
            Op::Compare(i) => {
                self.project()?;
                self.snapshots.get(i).ok_or("Snapshot missing.")?;
                self.pane = Pane::Compare(i);
            }
            Op::ConfirmSource => {
                let Pane::SourcePreview {
                    base, candidate, ..
                } = &self.pane
                else {
                    return Err("Preview the source first.".into());
                };
                let Some(Document::Draft(editor)) = &mut self.document else {
                    return Err("Open a remix first.".into());
                };
                apply_source_changed(editor, base, &source_json(candidate)?)?;
                self.pane = Pane::Canvas;
                return Ok("Source applied. Run again to test it.");
            }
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
                self.begin_review(source, Intent::Snapshot(i))?;
            }
            Op::Remix => self.begin_review(self.project()?.clone(), Intent::Remix)?,
            Op::Acknowledge(i) => {
                let Pane::Review(review) = &mut self.pane else {
                    return Err("No pending review.".into());
                };
                review.acknowledge(i)?;
            }
            Op::PreviousClaim(i) => {
                let Pane::Review(review) = &mut self.pane else {
                    return Err("No pending review.".into());
                };
                review.previous_claim(i)?;
            }
            Op::Finish => {
                let Pane::Review(review) = &mut self.pane else {
                    return Err("No pending review.".into());
                };
                // Imported packages and room copies are detached snapshots.
                // Local references must still resolve to the reviewed contents.
                match review.intent() {
                    Intent::Remix => {
                        review.require_source(self.document.as_ref().map(Document::project))?
                    }
                    Intent::Snapshot(i) => {
                        review.require_source(self.snapshots.get(i).map(|s| &s.project))?
                    }
                    _ => {}
                }
                self.document = Some(review.finish()?);
                self.slot = None;
                self.session = None;
                self.pane = Pane::Canvas;
                return Ok(if matches!(self.document, Some(Document::ReadOnly(_))) {
                    "Opened read-only. Choose Duplicate / Remix for a separate editable copy."
                } else {
                    "Independent draft created. Preview each edit before applying it."
                });
            }
            Op::Back => {
                self.credentials.clear();
                self.pane = Pane::Canvas;
            }
            Op::Controls => {
                if !matches!(self.pane, Pane::Canvas | Pane::Remove(_)) {
                    return Err("Return to the draft first.".into());
                }
                self.editor()?;
                self.pane = Pane::Controls;
            }
            Op::ReviewRemoval(i) => {
                if !matches!(self.pane, Pane::Controls) {
                    return Err("Open Controls first.".into());
                }
                let controls = &self.editor()?.project().controls;
                if controls.len() <= 1 || i >= controls.len() {
                    return Err("Select a removable control.".into());
                }
                self.pane = Pane::Remove(i);
            }
            Op::Layout(edit) => {
                let Some(Document::Draft(editor)) = &mut self.document else {
                    return Err("Remix this read-only project to edit it.".into());
                };
                edit.apply(editor, &self.pane)?;
                self.pane = Pane::Controls;
                return Ok("Layout updated. Undo restores the previous draft.");
            }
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
            Op::Preview | Op::Apply => {
                let values = self.values(cx)?;
                let Pane::Form(form) = &mut self.pane else {
                    return Err("No field selected.".into());
                };
                let document = self.document.as_mut().ok_or("Open a project first.")?;
                if matches!(op, Op::Preview) {
                    form.preview(document, values)?;
                    return Ok(
                        "Preview only. Apply to update the draft and reset both simulations.",
                    );
                }
                let saving = matches!(form.field, Field::Name);
                if saving {
                    self.save(Some(&values[0]))?;
                } else {
                    form.apply(document, values)?;
                }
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
                if !matches!(self.pane, Pane::Controls) {
                    self.pane = Pane::Canvas;
                }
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let studio = &mut self.app_studio;
        let current = studio.draft().ok_or("Open a remix first.")?;
        let candidate = match preview_source(current, base, edited) {
            Ok(candidate) => candidate,
            Err(error) => {
                studio.status = Err(error.clone());
                return Err(error);
            }
        };
        if &candidate == current {
            studio.status = Ok("Source unchanged.");
            return Ok(());
        }
        studio.pane = Pane::SourcePreview {
            base: base.to_owned(),
            candidate: Box::new(candidate),
            // The source panel clears its active widget on successful submit.
            // Keep the exact buffer and widget history until confirmation.
            buffer: Box::new(std::mem::replace(
                &mut self.project_source,
                project_source::Source::new(window, cx),
            )),
        };
        studio.status = Ok("Preview only. Your draft and simulations are unchanged.");
        self.dialog_scroll.set_offset(point(px(0.), px(0.)));
        Ok(())
    }

    pub(super) fn app_studio_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let on_click = |button: Stateful<Div>, op: Op| {
            let token = self.app_studio.click_token.clone();
            let activate =
                move |this: &mut Iarsee, window: &mut Window, cx: &mut Context<Iarsee>| {
                    if this.menu.is_some()
                        || this.ws.results.is_some()
                        || !this.take_studio_click(&token)
                    {
                        return;
                    }
                    if matches!(op, Op::Credentials) {
                        this.begin_credentials(window, cx);
                        return;
                    }
                    if let Op::Suggest(action) = &op {
                        let result = this.suggestion(*action, window, cx);
                        this.app_studio.status = result;
                        this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                        window.focus(&this.panel_focus, cx);
                        cx.notify();
                        return;
                    }
                    let studio = &mut this.app_studio;
                    if matches!(op, Op::Back)
                        && let Pane::SourcePreview { buffer, .. } = &mut studio.pane
                    {
                        std::mem::swap(&mut this.project_source, buffer.as_mut());
                    }
                    let before = if op.edits_draft(&studio.pane) {
                        studio.project().ok().cloned()
                    } else {
                        None
                    };
                    studio.status = studio.act(op.clone(), window, cx);
                    // A focused input leaving the tree can otherwise strand Escape
                    // and the next command on a widget that is no longer visible.
                    if matches!(op, Op::Preview)
                        || !matches!(studio.pane, Pane::Form(_) | Pane::Explore)
                    {
                        window.focus(&this.panel_focus, cx);
                    }
                    // Reopening even an identical snapshot starts new runs. Edits
                    // within a draft only retire the runs when its definition changes.
                    let replaced = matches!(op, Op::Finish);
                    let changed = before
                        .as_ref()
                        .is_some_and(|p| studio.project().ok() != Some(p));
                    if studio.status.is_ok() && (replaced || changed) {
                        studio.session = None;
                        this.simulation_lab = Default::default();
                        if replaced {
                            this.project_source = project_source::Source::new(window, cx);
                        }
                    } else if studio.status.is_ok() && before.is_some() {
                        studio.status = Ok("Draft unchanged.");
                    }
                    if studio.status.is_err() || !matches!(op, Op::Simulate(_)) {
                        this.dialog_scroll.set_offset(point(px(0.), px(0.)));
                    }
                    cx.notify();
                };
            let keyboard = activate.clone();
            button
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let key = &event.keystroke;
                    let m = &key.modifiers;
                    let action = edit::button_key(
                        key.key.as_str(),
                        m.control || m.alt || m.platform || m.shift,
                        event.is_held,
                    );
                    if action == edit::ButtonKey::Pass {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    if action == edit::ButtonKey::Activate {
                        keyboard(this, window, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| activate(this, window, cx)))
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
        let focus = t.accent;
        let focus_text = t.bg;
        let primary = matches!(
            op,
            Op::New
                | Op::Run
                | Op::Finish
                | Op::Preview
                | Op::Apply
                | Op::ConfirmSource
                | Op::Acknowledge(_)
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
            .when(op.snapshot_tab_stop(&self.ui.app_studio.pane), |button| {
                button
                    .tab_index(0)
                    .tab_stop(true)
                    .focus(move |s| s.bg(rgb(focus)).text_color(rgb(focus_text)))
            })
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
            Pane::Credentials => self.credentials(cx),
            Pane::Suggestions(session) => self.suggestions(session),
            Pane::Explore => self.explore(cx),
            Pane::Compare(i) => {
                let mut pane = col().gap_2().child(tools().child(self.button("Snapshots", 0, Op::Library)).child(back()));
                if let (Ok(current), Some(saved)) = (studio.project(), studio.snapshots.get(*i)) {
                    pane = pane.child(format!("Current canvas → {:?}", saved.name))
                        .child(self.ui.panel_note("Comparison only. Opening the snapshot requires a separate review."))
                        .child(self.differences(current, &saved.project));
                }
                pane
            }
            Pane::SourcePreview { candidate, .. } => {
                let mut pane = col().gap_2().child(tools()
                    .child(self.button("Confirm source edits", 0, Op::ConfirmSource))
                    .child(self.button("Keep editing", 0, Op::Back)))
                    .child(self.ui.panel_note("Confirm to apply as one undo step and clear both simulations. Keep editing returns to your original JSON buffer."))
                    .child(self.preview(candidate, false, None));
                if let Ok(explorer) = Explorer::new(candidate) {
                    pane = pane.children(explorer.diagnostics().into_iter().map(|hint|
                        self.ui.panel_note(format!("{} · {}", hint.entry.control.id(), hint.hint))));
                }
                if let Ok(current) = studio.project() {
                    pane = pane.child(self.differences(current, candidate));
                }
                pane
            }
            Pane::Controls => self.controls(None),
            Pane::Remove(i) => self.controls(Some(*i)),
            Pane::Review(review) => self.review(review),
            Pane::Form(form) => self.form(form),
            Pane::License => col().gap_2()
                .child(tag("YOUR CONTRIBUTION ONLY", t.warning))
                .child("Choose CC0-1.0 only if you own the rights and intend to dedicate your contribution to the public domain.")
                .child(self.ui.panel_note("Earlier claims stay unchanged. Undo cannot retract a copy you have already shared."))
                .child(tools().child(back()).child(self.button("Dedicate my contribution under CC0-1.0", 0, Op::ConfirmCc0))),
            Pane::Inspect => {
                let mut pane = col().gap_2().child(back());
                if let Ok(p) = studio.project() {
                    if let Ok(text)=iarsee_studio::review::inspect(p) {
                        pane=pane.child(Label::new(text).selectable(true));
                    }
                    if let Some(saved) = studio.slot.and_then(|index|studio.snapshots.get(index)) {
                        pane = pane.child(format!("{:?} → Current canvas", saved.name))
                            .child(self.differences(&saved.project, p));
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
                        .when(studio.document.is_some(), |r| r.child(self.button("Compare", i, Op::Compare(i))))
                        .child(self.button("Review snapshot", i, Op::Reopen(i)))
                        .child(div().flex_1().min_w_0().child(format!("{:?} · {}", s.name, s.project.title)))
                })),
        };
        col()
            .flex_none()
            .gap_2()
            .text_size(px(13.))
            .child(tag(
                if matches!(studio.pane, Pane::Suggestions(_)) {
                    "OPTIONAL PROVIDER  /  REVIEW BEFORE SENDING"
                } else {
                    "OFFLINE  /  SYNTHETIC DATA  /  NO CAPABILITIES"
                },
                t.muted,
            ))
            .child(self.ui.panel_note(
                "Tab / Shift+Tab to move · Enter or Space to activate a focused button.",
            ))
            .child(match &studio.status {
                Err(message) => tag(format!("Check project · {message}"), t.danger),
                Ok(message) => tag(*message, t.secondary),
            })
            .child(body)
    }

    fn differences(&self, before: &Project, after: &Project) -> Div {
        match iarsee_studio::review::compare(before, after) {
            Ok(report) => col().child(Label::new(report).selectable(true)),
            Err(error) => tag(error, self.ui.ws.theme.danger),
        }
    }

    fn explore(&self, cx: &Context<Iarsee>) -> Div {
        let studio = &self.ui.app_studio;
        let mut pane = col().gap_2().child(
            tools()
                .child(self.button("Back", 0, Op::Back))
                .child(self.button("Inspect / Export", 0, Op::Inspect)),
        );
        let Ok(explorer) = studio.project().and_then(Explorer::new) else {
            return pane.child("Open a valid project to browse controls.");
        };
        let query = studio.inputs[0].read(cx).value();
        pane = pane.child(Input::new(&studio.inputs[0]).small());
        if query.len() > MAX_FIELD_BYTES {
            return pane.child("Use at most 160 bytes.");
        }
        let hints = explorer.diagnostics();
        let mut matches = explorer.search(&query).peekable();
        if matches.peek().is_none() {
            return pane.child("No matching controls. Clear the search to show all.");
        }
        pane.children(matches.map(|entry| {
            col()
                .gap_1()
                .child(tag(
                    format!("{}. {}", entry.position, entry.control.id()),
                    self.ui.ws.theme.secondary,
                ))
                .child(self.control(
                    entry.position - 1,
                    entry.control,
                    None,
                    matches!(studio.document, Some(Document::Draft(_))),
                ))
                .children(
                    hints
                        .iter()
                        .filter(|hint| hint.entry.position == entry.position)
                        .map(|hint| self.ui.panel_note(hint.hint)),
                )
        }))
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
        let p = review.source();
        let (title, finish) = match review.intent() {
            Intent::New => ("BUNDLED STARTER", "Create draft"),
            Intent::Open => ("PACKAGE REVIEW", "Open read-only"),
            Intent::Snapshot(_) => ("SNAPSHOT REVIEW", "Open read-only"),
            Intent::Remix | Intent::RoomRemix => ("DUPLICATE / REMIX", "Create independent remix"),
        };
        let opening = matches!(review.intent(), Intent::Open | Intent::Snapshot(_));
        let mut pane = col().gap_2()
            .child(tools().child(self.button("Cancel", 0, Op::Back)).child(tag(title, t.accent)))
            .child(format!("{:?} · {} · revision {}", p.title, p.id, p.revision))
            .child(self.ui.panel_note("Claims are unverified. Check sources and terms independently. Review grants no permissions and starts no simulation."));
        if let Intent::Snapshot(i) = review.intent() {
            let studio = &self.ui.app_studio;
            let Some(saved) = studio.snapshots.get(i) else {
                return pane.child(tag(
                    "Snapshot missing. Cancel and reopen Snapshots.",
                    t.danger,
                ));
            };
            if let Some(current) = &studio.document {
                pane = pane.child(format!("Current canvas → {:?}", saved.name));
                let Ok((summary, warning)) = snapshot_summary(current.project(), p) else {
                    return pane.child(tag("Comparison unavailable. Cancel and retry.", t.danger));
                };
                pane = pane.child(self.ui.panel_note(summary));
                if let Some(message) = warning {
                    pane = pane.child(tag(message, t.warning));
                }
            } else {
                pane = pane.child(format!("Snapshot: {:?}", saved.name));
            }
        }
        if let Some(previous) = review.reviewed().checked_sub(1) {
            pane = pane.child(tools().child(self.button(
                "Previous claim",
                previous,
                Op::PreviousClaim(previous),
            )));
        }
        if let Some(a) = p.lineage.get(review.reviewed()) {
            let index = review.reviewed();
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
        pane.child(tag("STATIC PREVIEW", t.secondary))
            .child(self.preview(p, false, None))
            .child(self.source(p))
    }

    fn form(&self, form: &Form) -> Div {
        let field = form.field;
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
        let action = if matches!(field, Field::Name) {
            self.button("Save snapshot", 0, Op::Apply)
        } else if form.candidate().is_some() {
            self.button("Apply changes", 0, Op::Apply)
        } else {
            self.button("Preview changes", 0, Op::Preview)
        };
        pane = pane.child(
            tools()
                .child(action)
                .child(self.button("Cancel", 0, Op::Back)),
        );
        if let Some(candidate) = form.candidate()
            && let Ok(current) = self.ui.app_studio.project()
        {
            pane = pane
                .child(tag("STATIC PREVIEW", self.ui.ws.theme.secondary))
                .child(self.preview(candidate, false, None))
                .child(self.differences(current, candidate));
        }
        pane
    }

    fn controls(&self, removing: Option<usize>) -> Div {
        let t = &self.ui.ws.theme;
        let Some(Document::Draft(editor)) = &self.ui.app_studio.document else {
            return col().child(self.button("Back", 0, Op::Back));
        };
        let controls = &editor.project().controls;
        let count = controls.len();
        if let Some(i) = removing {
            let cancel = self.button("Cancel", 0, Op::Controls);
            let Some(control) = controls.get(i) else {
                return col().child(cancel);
            };
            return col()
                .gap_2()
                .child(tag("REMOVE CONTROL?", t.warning))
                .child(format!(
                    "{}. {} · {:?}",
                    i + 1,
                    control.id(),
                    control.label()
                ))
                .child(self.ui.panel_note(
                    "This removes the control and its settings from the draft. Undo restores them.",
                ))
                .child(tools().child(cancel).child(self.button(
                    "Confirm removal",
                    i,
                    Op::Layout(LayoutEdit::Remove(i)),
                )));
        }
        let mut header = tools()
            .child(self.button("Back", 0, Op::Back))
            .child(tag(
                format!("CONTROLS · {count} / {MAX_CONTROLS}"),
                t.accent,
            ))
            .child(self.button("Undo", 0, Op::Undo))
            .child(self.button("Redo", 0, Op::Redo));
        if count < MAX_CONTROLS {
            header = header
                .child(self.button("Add text", 0, Op::Layout(LayoutEdit::AddText)))
                .child(self.button("Add counter", 0, Op::Layout(LayoutEdit::AddCounter)))
                .child(self.button("Add poll", 0, Op::Layout(LayoutEdit::AddPoll)));
        } else {
            header = header.child(tag("Remove a control to add another.", t.warning));
        }
        let diagnostics = match Explorer::new(editor.project()) {
            Ok(explorer) => explorer.diagnostics(),
            Err(_) => {
                header = header.child(tag("Draft hints unavailable.", t.muted));
                Vec::new()
            }
        };
        let hint = "Changes apply immediately and clear both simulations. Undo and Redo use the full draft history. Back returns to labels, steps and choices.";
        col()
            .gap_2()
            .child(header)
            .child(self.ui.panel_note(hint))
            .children(controls.iter().enumerate().map(|(i, control)| {
                let kind = match control {
                    Control::Text { .. } => "Text",
                    Control::Counter { .. } => "Counter",
                    Control::Poll { .. } => "Poll",
                };
                let label = format!("{} · {}", control.id(), control.label());
                let mut item = row()
                    .flex_none()
                    .gap_1()
                    .child(tag(format!("{}. {kind}", i + 1), t.secondary))
                    .child(div().flex_1().min_w_0().truncate().child(label));
                if i > 0 {
                    item = item.child(self.button("Up", i, Op::Layout(LayoutEdit::Up(i))));
                }
                if i + 1 < count {
                    item = item.child(self.button("Down", i, Op::Layout(LayoutEdit::Down(i))));
                }
                if count > 1 {
                    item = item.child(self.button("Remove…", i, Op::ReviewRemoval(i)));
                }
                let mut hints = diagnostics
                    .iter()
                    .filter(|d| d.entry.position == i + 1)
                    .map(|d| self.ui.panel_note(d.hint));
                match hints.next() {
                    Some(first) => col()
                        .flex_none()
                        .gap_1()
                        .child(item)
                        .child(first)
                        .children(hints),
                    None => item,
                }
            }))
    }

    fn canvas(&self, cx: &Context<Iarsee>) -> Div {
        let t = &self.ui.ws.theme;
        let studio = &self.ui.app_studio;
        let mut pane = col().gap_2().child(
            tools()
                .child(self.button("New from bundled poll", 0, Op::New))
                .child(self.button("Import clipboard JSON", 0, Op::Import))
                .child(self.button("Snapshots", 0, Op::Library))
                .child(self.button("Provider keys", 0, Op::Credentials)),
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
                .child(self.button(
                    "Model suggestions",
                    0,
                    Op::Suggest(suggestions::Action::Open),
                ))
                .child(self.button("Redo", 0, Op::Redo));
        }
        actions = actions
            .child(self.button("Save", 0, Op::Save))
            .child(self.button("Save As", 0, Op::Edit(Field::Name)))
            .child(self.button("Find controls", 0, Op::Explore))
            .child(self.button("Inspect / Export", 0, Op::Inspect));
        match Editor::check_remix(p) {
            Ok(()) => actions = actions.child(self.button("Duplicate / Remix", 0, Op::Remix)),
            Err(reason) => {
                pane = pane.child(self.ui.panel_note(format!("Remix unavailable: {reason}.")))
            }
        }
        if !editing {
            pane = pane.child(self.ui.panel_note("Read-only. Review the source and create an independent remix to edit. The original stays unchanged."));
        }
        if editing {
            actions = actions.child(self.button("Controls", 0, Op::Controls));
        }
        pane = pane.child(actions.children(self.ui.studio_room_link(cx)));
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
            .when(editing, |view|view
                .child(self.ui.panel_note("Apply all edits opens a static preview for confirmation. Run and Save use the last confirmed draft."))
                .child(self.ui.project_source_panel(cx))
                .when_some(studio.status.as_ref().err(), |v, error| v.child(self.ui.panel_note(error.clone()))))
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
        Control, Document, Editor, Field, Intent, LayoutEdit, MAX_CONTROLS, Op, Pane, Review,
        apply_source_changed, bundled_project, decode, export,
    };

    fn draft() -> Editor {
        Editor::reviewed_remix(&bundled_project(), "Local creator", |_| Ok(true)).unwrap()
    }

    #[test]
    fn keyboard_can_reach_preview_apply_cancel_and_remix_controls() {
        let doc = Document::Draft(draft());
        for op in [
            Op::Edit(Field::Label(0)),
            Op::Controls,
            Op::Undo,
            Op::Redo,
            Op::Run,
            Op::Remix,
        ] {
            assert!(op.snapshot_tab_stop(&Pane::Canvas));
        }
        let pane = Pane::Form(super::Form::new(Field::Step(1), &doc).unwrap());
        for op in [Op::Preview, Op::Apply, Op::Back] {
            assert!(op.snapshot_tab_stop(&pane));
        }
        let pane = Pane::Review(Review::new(bundled_project(), Intent::Remix).unwrap());
        for op in [
            Op::Acknowledge(0),
            Op::PreviousClaim(0),
            Op::Finish,
            Op::Back,
        ] {
            assert!(op.snapshot_tab_stop(&pane));
        }
    }

    #[test]
    fn navigation_and_snapshot_saves_preserve_the_lab() {
        assert!(!Op::Explore.edits_draft(&Pane::Canvas));
        assert!(!Op::Compare(0).edits_draft(&Pane::Library));
        assert!(Op::Compare(0).snapshot_tab_stop(&Pane::Library));
        assert!(Op::Library.snapshot_tab_stop(&Pane::Compare(0)));
        assert!(Op::ConfirmSource.edits_draft(&Pane::Canvas));
        assert!(!Op::Save.edits_draft(&Pane::Canvas));
        let doc = Document::Draft(draft());
        let form = |field| Pane::Form(super::Form::new(field, &doc).unwrap());
        assert!(!Op::Apply.edits_draft(&form(Field::Name)));
        assert!(!Op::Controls.edits_draft(&Pane::Canvas));
        assert!(!Op::ReviewRemoval(0).edits_draft(&Pane::Controls));
        assert!(!Op::Controls.edits_draft(&Pane::Remove(0)));
        assert!(Op::Layout(LayoutEdit::AddPoll).edits_draft(&Pane::Controls));
        assert!(!Op::Preview.edits_draft(&form(Field::Step(1))));
        assert!(Op::Apply.edits_draft(&form(Field::Step(1))));
    }

    #[test]
    fn layout_appends_valid_defaults_and_skips_ids_of_other_kinds() {
        let mut editor = draft();
        editor
            .add_control(Control::Text {
                id: "poll1".into(),
                label: "Taken".into(),
            })
            .unwrap();
        let before = editor.project().clone();
        for edit in [
            LayoutEdit::AddText,
            LayoutEdit::AddCounter,
            LayoutEdit::AddPoll,
        ] {
            edit.apply(&mut editor, &Pane::Controls).unwrap();
        }
        let p = editor.project();
        assert_eq!(decode(&export(p).unwrap()).unwrap(), *p);
        assert_eq!(&p.controls[..4], &before.controls);
        assert!(matches!(&p.controls[4], Control::Text { .. }));
        assert!(matches!(&p.controls[5], Control::Counter { step: 1, .. }));
        assert!(matches!(&p.controls[6], Control::Poll { id, options, .. }
            if id == "poll2" && options.len() == 2));
        for _ in 0..3 {
            editor.undo().unwrap();
        }
        assert_eq!(editor.project(), &before);
    }

    #[test]
    fn layout_moves_and_confirmed_removal_are_single_undo_steps() {
        let mut editor = draft();
        let original = editor.project().clone();
        let base = iarsee_studio::source_edit::source_json(&original).unwrap();
        LayoutEdit::Up(2)
            .apply(&mut editor, &Pane::Controls)
            .unwrap();
        let moved = editor.project().clone();
        assert_eq!(moved.controls[1], original.controls[2]);
        assert!(apply_source_changed(&mut editor, &base, &base).is_err());
        let remove = LayoutEdit::Remove(1);
        assert!(remove.apply(&mut editor, &Pane::Controls).is_err());
        assert!(remove.apply(&mut editor, &Pane::Remove(0)).is_err());
        remove.apply(&mut editor, &Pane::Remove(1)).unwrap();
        assert_eq!(editor.project().controls, original.controls[..2]);
        editor.undo().unwrap();
        assert_eq!(editor.project(), &moved);
        editor.undo().unwrap();
        assert_eq!(editor.project(), &original);
        editor.redo().unwrap();
        LayoutEdit::Down(1)
            .apply(&mut editor, &Pane::Controls)
            .unwrap();
        assert_eq!(editor.project(), &original);
        assert!(editor.redo().is_err());
    }

    #[test]
    fn invalid_layout_actions_preserve_bounds_and_history() {
        let mut editor = draft();
        for i in [2, 1] {
            LayoutEdit::Remove(i)
                .apply(&mut editor, &Pane::Remove(i))
                .unwrap();
        }
        let one = editor.project().clone();
        assert!(
            LayoutEdit::Remove(0)
                .apply(&mut editor, &Pane::Remove(0))
                .is_err()
        );
        assert!(
            LayoutEdit::AddPoll
                .apply(&mut editor, &Pane::Canvas)
                .is_err()
        );
        for edit in [
            LayoutEdit::Up(0),
            LayoutEdit::Down(0),
            LayoutEdit::Down(usize::MAX),
        ] {
            assert!(edit.apply(&mut editor, &Pane::Controls).is_err());
        }
        assert_eq!(editor.project(), &one);
        for _ in 1..MAX_CONTROLS {
            LayoutEdit::AddText
                .apply(&mut editor, &Pane::Controls)
                .unwrap();
        }
        let full = editor.project().clone();
        assert_eq!(full.controls.len(), 12);
        assert!(
            LayoutEdit::AddCounter
                .apply(&mut editor, &Pane::Controls)
                .is_err()
        );
        assert_eq!(editor.project(), &full);
        editor.undo().unwrap();
        assert_eq!(editor.project().controls.len(), 11);
        editor.redo().unwrap();
        assert_eq!(editor.project(), &full);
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
    fn snapshot_summary_compares_canvas_to_saved_version() {
        let current = bundled_project();
        let mut saved = current.clone();
        assert_eq!(
            super::snapshot_summary(&current, &saved).unwrap(),
            ("No project changes".into(), None)
        );
        saved.controls.remove(0);
        saved.controls[0] = Control::Counter {
            id: "counter".into(),
            label: "Claps".into(),
            step: 2,
        };
        saved.title = "Earlier version".into();
        let (text, warning) = super::snapshot_summary(&current, &saved).unwrap();
        assert_eq!(
            text,
            "Controls: 1 removed, 2 moved, 1 edited · Title changed"
        );
        assert!(warning.is_none());
        assert!(
            super::snapshot_summary(&saved, &current)
                .unwrap()
                .0
                .contains("1 added")
        );
    }

    #[test]
    fn snapshot_claim_changes_warn_even_with_identical_controls() {
        let current = bundled_project();
        let mut saved = current.clone();
        saved.lineage[0].author = "Another author".into();
        let (text, warning) = super::snapshot_summary(&current, &saved).unwrap();
        assert_ne!(text, "No project changes");
        assert!(warning.unwrap().contains("Attribution"));
        saved.lineage[0].license = "Unspecified".into();
        assert!(
            super::snapshot_summary(&current, &saved)
                .unwrap()
                .1
                .unwrap()
                .contains("License")
        );
        saved.lineage.clear();
        assert!(super::snapshot_summary(&current, &saved).is_err());
    }

    #[test]
    fn snapshot_keyboard_path_rechecks_claims_after_going_back() {
        assert!(Op::Library.snapshot_tab_stop(&Pane::Canvas));
        assert!(Op::Reopen(0).snapshot_tab_stop(&Pane::Library));
        assert!(Op::Back.snapshot_tab_stop(&Pane::Library));
        let source = draft().project().clone();
        let mut review = Review::new(source.clone(), Intent::Snapshot(0)).unwrap();
        assert!(review.previous_claim(0).is_err());
        review.acknowledge(0).unwrap();
        review.acknowledge(1).unwrap();
        assert!(review.previous_claim(0).is_err());
        review.previous_claim(1).unwrap();
        assert!(review.previous_claim(1).is_err());
        assert!(review.finish().is_err());
        let pane = Pane::Review(review);
        for op in [Op::Back, Op::PreviousClaim(0), Op::Acknowledge(1)] {
            assert!(op.snapshot_tab_stop(&pane));
            assert!(!op.edits_draft(&pane));
        }
        let Pane::Review(mut review) = pane else {
            unreachable!()
        };
        review.acknowledge(1).unwrap();
        assert!(matches!(review.finish(), Ok(Document::ReadOnly(p)) if p == source));
        assert!(Op::Finish.snapshot_tab_stop(&Pane::Review(review)));
        let mut imported = Review::new(source, Intent::Open).unwrap();
        imported.acknowledge(0).unwrap();
        imported.previous_claim(0).unwrap();
        assert!(imported.finish().is_err());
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
        let mut received = Review::new(source.clone(), Intent::Snapshot(0)).unwrap();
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
