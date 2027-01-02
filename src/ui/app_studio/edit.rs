//! The form owns its preview. Leaving the form drops approval, even when a
//! subsequent document has the same ID, revision and visible fields.
use iarsee_studio::{
    Editor, Project,
    source_edit::{apply_source, source_json},
};

pub(crate) enum Document {
    Draft(Editor),
    ReadOnly(Project),
}

impl Document {
    pub(crate) fn project(&self) -> &Project {
        match self {
            Self::Draft(editor) => editor.project(),
            Self::ReadOnly(project) => project,
        }
    }

    fn draft(&self) -> Result<&Editor, String> {
        match self {
            Self::Draft(editor) => Ok(editor),
            Self::ReadOnly(_) => Err("Create an independent remix before editing.".into()),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Intent {
    New,
    Open,
    Snapshot(usize),
    Remix,
    RoomRemix,
}

// There is no setter for either the snapshot or its purpose. Opening and
// remixing must start distinct reviews, even for byte-identical packages.
pub(crate) struct Review {
    source: Project,
    intent: Intent,
    reviewed: usize,
}

impl Review {
    pub(crate) fn new(source: Project, intent: Intent) -> Result<Self, String> {
        iarsee_studio::export(&source)?;
        Ok(Self {
            source,
            intent,
            reviewed: 0,
        })
    }

    pub(crate) fn source(&self) -> &Project {
        &self.source
    }

    pub(crate) fn intent(&self) -> Intent {
        self.intent
    }

    pub(crate) fn reviewed(&self) -> usize {
        self.reviewed
    }

    pub(crate) fn require_source(&mut self, current: Option<&Project>) -> Result<(), String> {
        if current != Some(&self.source) {
            self.reviewed = 0;
            return Err("Source changed. Cancel and start a fresh review.".into());
        }
        Ok(())
    }

    pub(crate) fn acknowledge(&mut self, index: usize) -> Result<(), String> {
        if index != self.reviewed || index >= self.source.lineage.len() {
            return Err("Review the current claim first.".into());
        }
        self.reviewed += 1;
        Ok(())
    }

    pub(crate) fn previous_claim(&mut self, index: usize) -> Result<(), String> {
        if self.reviewed.checked_sub(1) != Some(index) {
            return Err("No previous claim.".into());
        }
        self.reviewed = index;
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<Document, String> {
        let claims = &self.source.lineage;
        if self.reviewed != claims.len() {
            return Err("Review every claim before continuing.".into());
        }
        self.reviewed = 0;
        match self.intent {
            Intent::Open | Intent::Snapshot(_) => Ok(Document::ReadOnly(self.source.clone())),
            Intent::New => Editor::remix(
                &self.source,
                "Local creator",
                &claims[0].source,
                &claims[0].license,
            )
            .map(Document::Draft),
            Intent::Remix | Intent::RoomRemix => {
                let mut accepted = claims.iter();
                Editor::reviewed_remix(&self.source, "Local creator", |claim| {
                    Ok(accepted.next() == Some(claim))
                })
                .map(Document::Draft)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Field {
    Appearance,
    Label(usize),
    Step(usize),
    Choices(usize),
    Name,
}

pub(crate) type Values = [String; 8];

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ButtonKey {
    Pass,
    ConsumeRepeat,
    Activate,
}

pub(crate) fn button_key(key: &str, modified: bool, held: bool) -> ButtonKey {
    if modified || !matches!(key, "enter" | "space") {
        ButtonKey::Pass
    } else if held {
        ButtonKey::ConsumeRepeat
    } else {
        ButtonKey::Activate
    }
}

struct Pending {
    base: String,
    values: Values,
    candidate: Project,
}

pub(crate) struct Form {
    pub(crate) field: Field,
    pending: Option<Box<Pending>>,
}

impl Form {
    pub(crate) fn new(field: Field, document: &Document) -> Result<Self, String> {
        if !matches!(field, Field::Name) {
            document.draft()?;
        }
        Ok(Self {
            field,
            pending: None,
        })
    }

    pub(crate) fn candidate(&self) -> Option<&Project> {
        self.pending.as_ref().map(|p| &p.candidate)
    }

    pub(crate) fn invalidate(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub(crate) fn preview(&mut self, document: &Document, values: Values) -> Result<(), String> {
        self.invalidate();
        let current = document.draft()?.project();
        let mut next = Editor::resume_local(current.clone())?;
        let id = |i: usize| {
            current
                .controls
                .get(i)
                .map(|c| c.id())
                .ok_or("Control missing.")
        };
        match self.field {
            Field::Appearance => next.set_appearance(&values[0], &values[1])?,
            Field::Label(i) => next.set_label(id(i)?, &values[0])?,
            Field::Step(i) => {
                let step = values[0]
                    .trim()
                    .parse()
                    .map_err(|_| "Enter a whole number from 1 to 100.")?;
                next.set_counter_step(id(i)?, step)?;
            }
            Field::Choices(i) => next.set_poll_options(
                id(i)?,
                values
                    .iter()
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
                    .collect(),
            )?,
            Field::Name => return Err("Save snapshot names separately.".into()),
        }
        if next.project() == current {
            return Err("Change a value before previewing.".into());
        }
        self.pending = Some(Box::new(Pending {
            base: source_json(current)?,
            values,
            candidate: next.project().clone(),
        }));
        Ok(())
    }

    pub(crate) fn apply(&mut self, document: &mut Document, values: Values) -> Result<(), String> {
        // Re-read the widgets too: a change event may still be queued.
        let pending = self.pending.take().ok_or("Preview your changes first.")?;
        if pending.values != values {
            return Err("Values changed. Preview them again.".into());
        }
        let Document::Draft(editor) = document else {
            return Err("Create an independent remix before editing.".into());
        };
        apply_source(editor, &pending.base, &source_json(&pending.candidate)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_studio::bundled_project;

    fn draft() -> Document {
        Document::Draft(Editor::reviewed_remix(&bundled_project(), "Sam", |_| Ok(true)).unwrap())
    }

    fn values(first: &str) -> Values {
        let mut fields = Values::default();
        fields[0] = first.into();
        fields
    }

    #[test]
    fn holding_preview_key_cannot_trigger_apply_or_accept_the_next_claim() {
        for key in ["enter", "space"] {
            assert_eq!(button_key(key, false, false), ButtonKey::Activate);
            assert_eq!(button_key(key, false, true), ButtonKey::ConsumeRepeat);
            assert_eq!(button_key(key, true, false), ButtonKey::Pass);
        }
        for key in ["tab", "escape", "a"] {
            assert_eq!(button_key(key, false, false), ButtonKey::Pass);
        }
    }

    #[test]
    fn open_review_cannot_authorize_remix_or_be_replayed() {
        for intent in [Intent::Open, Intent::Snapshot(0)] {
            let mut opening = Review::new(bundled_project(), intent).unwrap();
            if let Intent::Snapshot(i) = opening.intent() {
                assert_eq!(i, 0);
            }
            opening.acknowledge(0).unwrap();
            let Document::ReadOnly(received) = opening.finish().unwrap() else {
                panic!()
            };
            assert!(opening.finish().is_err());
            for intent in [Intent::Remix, Intent::RoomRemix] {
                let mut remix = Review::new(received.clone(), intent).unwrap();
                assert!(remix.finish().is_err());
                remix.acknowledge(0).unwrap();
                remix.previous_claim(0).unwrap();
                assert!(remix.finish().is_err());
                remix.acknowledge(0).unwrap();
                let Document::Draft(editor) = remix.finish().unwrap() else {
                    panic!()
                };
                assert_ne!(editor.project().id, received.id);
                assert_eq!(
                    editor.project().lineage.last().unwrap().license,
                    "Unspecified"
                );
                assert!(remix.finish().is_err());
            }
        }
    }

    #[test]
    fn changing_only_content_clears_claim_progress_even_after_restore() {
        let mut starter = Review::new(bundled_project(), Intent::New).unwrap();
        starter.acknowledge(0).unwrap();
        let Document::Draft(mut editor) = starter.finish().unwrap() else {
            panic!()
        };
        editor.offer_cc0();
        let mut review = Review::new(editor.project().clone(), Intent::Remix).unwrap();
        review.acknowledge(0).unwrap();
        review.acknowledge(1).unwrap();
        editor.set_counter_step("counter", 17).unwrap();
        assert_eq!(review.source().lineage, editor.project().lineage);
        assert!(review.require_source(Some(editor.project())).is_err());
        editor.undo().unwrap();
        review.require_source(Some(editor.project())).unwrap();
        assert_eq!(review.reviewed(), 0);
        assert!(review.finish().is_err());
    }

    #[test]
    fn typed_changes_retire_preview_even_if_reverted_or_notification_is_late() {
        let mut doc = draft();
        let mut form = Form::new(Field::Step(1), &doc).unwrap();
        let original = doc.project().clone();
        form.preview(&doc, values("5")).unwrap();
        assert!(form.invalidate());
        assert!(form.apply(&mut doc, values("5")).is_err());
        form.preview(&doc, values("5")).unwrap();
        assert!(form.apply(&mut doc, values("05")).is_err());
        assert!(form.apply(&mut doc, values("5")).is_err());
        form.preview(&doc, values("5")).unwrap();
        assert!(form.preview(&doc, values("101")).is_err());
        assert!(form.candidate().is_none());
        assert_eq!(doc.project(), &original);
    }

    #[test]
    fn same_revision_change_invalidates_review_and_undo_cannot_restore_it() {
        let mut doc = draft();
        let mut form = Form::new(Field::Label(0), &doc).unwrap();
        let fields = values("New greeting");
        form.preview(&doc, fields.clone()).unwrap();
        let Document::Draft(editor) = &mut doc else {
            unreachable!()
        };
        editor.set_counter_step("counter", 6).unwrap();
        assert!(form.apply(&mut doc, fields.clone()).is_err());
        let Document::Draft(editor) = &mut doc else {
            unreachable!()
        };
        editor.undo().unwrap();
        assert!(form.apply(&mut doc, fields).is_err());
    }

    #[test]
    fn received_copy_and_fresh_remix_cannot_inherit_apply() {
        let mut doc = draft();
        let Document::Draft(editor) = &mut doc else {
            unreachable!()
        };
        editor.offer_cc0();
        let mut received = Document::ReadOnly(doc.project().clone());
        let mut remix = Document::Draft(
            Editor::reviewed_remix(received.project(), "Lee", |_| Ok(true)).unwrap(),
        );
        let field = Field::Step(1);
        assert!(Form::new(field, &received).is_err());
        assert!(Form::new(Field::Name, &received).is_ok());
        let mut form = Form::new(field, &doc).unwrap();
        for target in [&mut received, &mut remix] {
            form.preview(&doc, values("9")).unwrap();
            assert!(form.apply(target, values("9")).is_err());
        }
        let mut fresh = Form::new(field, &remix).unwrap();
        assert!(fresh.apply(&mut remix, values("9")).is_err());
        fresh.preview(&remix, values("9")).unwrap();
        fresh.apply(&mut remix, values("9")).unwrap();
        assert_eq!(doc.project(), received.project());
    }

    #[test]
    fn preview_is_inert_then_commits_exactly_once_as_one_undo_step() {
        for (field, first, second) in [
            (Field::Appearance, "Updated", "#abc123"),
            (Field::Label(0), "Hello again", ""),
            (Field::Choices(2), "Tea", "Coffee"),
            (Field::Step(1), "7", ""),
        ] {
            let mut doc = draft();
            let before = doc.project().clone();
            let mut fields = values(first);
            fields[1] = second.into();
            let mut form = Form::new(field, &doc).unwrap();
            form.preview(&doc, fields.clone()).unwrap();
            let preview = form.candidate().unwrap().clone();
            assert_eq!(doc.project(), &before);
            form.apply(&mut doc, fields.clone()).unwrap();
            assert_eq!(doc.project(), &preview);
            assert!(form.apply(&mut doc, fields).is_err());
            let Document::Draft(editor) = &mut doc else {
                unreachable!()
            };
            editor.undo().unwrap();
            assert_eq!(editor.project(), &before);
            assert!(editor.undo().is_err());
        }
    }
}
