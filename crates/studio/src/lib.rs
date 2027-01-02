//! Inert project descriptions and bounded local and shared control state.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub mod assistant;
pub mod compare;
pub mod explorer;
pub mod live;
pub mod review;
pub mod simulation;
pub mod source_edit;

#[cfg(test)]
mod tests;

pub const MAX_PACKAGE_BYTES: usize = 32 * 1024;
const MAX_TEXT: usize = 160;
const MAX_CONTROLS: usize = 12;
const MAX_LINEAGE: usize = 16;
const MAX_HISTORY: usize = 32;
const MAX_ACTIONS: usize = 100;
const MAX_COUNT: i32 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    pub project: String,
    pub revision: u32,
    pub author: String,
    pub license: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceVersion {
    pub id: String,
    pub revision: u32,
    pub schema_version: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u8,
    pub id: String,
    pub revision: u32,
    pub parent: Option<SourceVersion>,
    pub title: String,
    pub accent: String,
    pub lineage: Vec<Attribution>,
    pub controls: Vec<Control>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "snake_case")]
pub enum Control {
    Text {
        id: String,
        label: String,
    },
    Counter {
        id: String,
        label: String,
        step: i32,
    },
    Poll {
        id: String,
        label: String,
        options: Vec<String>,
    },
}

impl Control {
    pub fn id(&self) -> &str {
        match self {
            Self::Text { id, .. } | Self::Counter { id, .. } | Self::Poll { id, .. } => id,
        }
    }
    pub fn label(&self) -> &str {
        match self {
            Self::Text { label, .. } | Self::Counter { label, .. } | Self::Poll { label, .. } => {
                label
            }
        }
    }
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_TEXT && !value.chars().any(char::is_control)
}
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Project {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 2 || !identifier(&self.id) || self.revision == 0 || !text(&self.title) {
            return Err("invalid version, identity, or title".into());
        }
        if let Some(parent) = &self.parent {
            if !identifier(&parent.id) || parent.revision == 0 || parent.schema_version != 2 {
                return Err("invalid immediate source version".into());
            }
        }
        if self.accent.len() != 7
            || !self.accent.starts_with('#')
            || !self.accent[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("accent must be #RRGGBB".into());
        }
        if self.lineage.is_empty() || self.lineage.len() > MAX_LINEAGE {
            return Err("attribution lineage required (maximum 16)".into());
        }
        let mut ancestors = BTreeSet::new();
        for a in &self.lineage {
            if a.revision == 0
                || !identifier(&a.project)
                || !ancestors.insert(&a.project)
                || ![&a.author, &a.license, &a.source].iter().all(|s| text(s))
            {
                return Err("invalid attribution".into());
            }
        }
        let mut newest = self.lineage.iter().rev();
        let current = newest.next().expect("nonempty lineage");
        if current.project != self.id || current.revision != self.revision {
            return Err("attribution does not match project identity and revision".into());
        }
        match (newest.next(), &self.parent) {
            (None, None) => {}
            (Some(a), Some(p)) if a.project == p.id && a.revision == p.revision => {}
            _ => return Err("attribution does not match immediate source".into()),
        }
        if self.controls.is_empty() || self.controls.len() > MAX_CONTROLS {
            return Err("invalid control count".into());
        }
        let mut ids = BTreeSet::new();
        for c in &self.controls {
            if !identifier(c.id()) || !text(c.label()) || !ids.insert(c.id()) {
                return Err("invalid or duplicate control".into());
            }
            match c {
                Control::Counter { step, .. } if !(1..=100).contains(step) => {
                    return Err("invalid counter step".into())
                }
                Control::Poll { options, .. } => {
                    let unique: BTreeSet<_> = options.iter().collect();
                    if !(2..=8).contains(&options.len())
                        || unique.len() != options.len()
                        || !options.iter().all(|o| text(o))
                    {
                        return Err("invalid poll options".into());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub fn decode(bytes: &[u8]) -> Result<Project, String> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err("package too large".into());
    }
    // Unknown field names and other parser diagnostics may contain terminal escapes.
    let project: Project = serde_json::from_slice(bytes).map_err(|e| {
        format!(
            "invalid project at line {}, column {}",
            e.line(),
            e.column()
        )
    })?;
    project.validate()?;
    Ok(project)
}

pub fn export(project: &Project) -> Result<Vec<u8>, String> {
    project.validate()?;
    let bytes = serde_json::to_vec_pretty(project).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err("package too large".into());
    }
    Ok(bytes)
}

/// Checks claims, not authenticity: the recipient must independently verify the source.
pub fn check_source(
    project: &Project,
    expected_source: &str,
    accepted_license: &str,
) -> Result<(), String> {
    project.validate()?;
    if project != &bundled_project()
        || expected_source != "bundled:community-poll-v1"
        || accepted_license != "CC0-1.0"
    {
        return Err("source or license does not match the reviewed claim".into());
    }
    Ok(())
}

/// Generates a random identity using the operating system; failure is never downgraded.
pub fn new_identity() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("secure random unavailable: {e}"))?;
    use std::fmt::Write as _;
    let mut id = String::from("remix-");
    for byte in bytes {
        write!(&mut id, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(id)
}

/// Each remix creates a new project and preserves all source claims.
pub struct Editor {
    project: Project,
    undo: VecDeque<Project>,
    redo: Vec<Project>,
}
impl Editor {
    /// Resume only an authenticated, owner-bound local editor snapshot.
    /// The host must keep untrusted imports on the reviewed remix path.
    pub fn resume_local(project: Project) -> Result<Self, String> {
        export(&project)?;
        if project.parent.is_none()
            || !project
                .lineage
                .last()
                .is_some_and(|a| a.source == "local remix")
            || project
                .lineage
                .iter()
                .rev()
                .skip(1)
                .any(|a| a.license != "CC0-1.0")
        {
            return Err("Expected a saved local remix".into());
        }
        Ok(Self {
            project,
            undo: VecDeque::new(),
            redo: Vec::new(),
        })
    }

    pub fn remix(
        source: &Project,
        author: &str,
        expected_source: &str,
        accepted_license: &str,
    ) -> Result<Self, String> {
        check_source(source, expected_source, accepted_license)?;
        Self::fork(source, author)
    }

    /// Review every source claim on this exact snapshot. CC0 is the only
    /// supported claim; the reviewer must independently verify the terms.
    pub fn reviewed_remix(
        source: &Project,
        author: &str,
        mut accept: impl FnMut(&Attribution) -> Result<bool, String>,
    ) -> Result<Self, String> {
        Self::check_remix(source)?;
        for claim in &source.lineage {
            if !accept(claim)? {
                return Err("source review declined; no remix created".into());
            }
        }
        Self::fork(source, author)
    }

    /// Explain whether attribution review can begin. This grants no permission.
    pub fn check_remix(source: &Project) -> Result<(), String> {
        source.validate()?;
        let starter = bundled_project();
        let original = &starter.lineage[0];
        for (i, a) in source.lineage.iter().enumerate() {
            if (a.project == starter.id || a.source == original.source)
                && (i != 0 || a != original || (source.id == starter.id && source != &starter))
            {
                return Err("conflicting bundled starter claim".into());
            }
        }
        if source.lineage.iter().any(|a| a.license != "CC0-1.0") {
            return Err("remix requires CC0-1.0 on every contribution".into());
        }
        if source.lineage.len() >= MAX_LINEAGE {
            return Err("the project has reached its attribution limit".into());
        }
        Ok(())
    }

    fn fork(source: &Project, author: &str) -> Result<Self, String> {
        if !text(author) || source.lineage.len() >= MAX_LINEAGE {
            return Err("author or lineage invalid".into());
        }
        let new_id = new_identity()?;
        let mut project = source.clone();
        project.parent = Some(SourceVersion {
            id: source.id.clone(),
            revision: source.revision,
            schema_version: source.version,
        });
        project.lineage.push(Attribution {
            project: new_id.clone(),
            revision: 1,
            author: author.into(),
            license: "Unspecified".into(),
            source: "local remix".into(),
        });
        project.id = new_id;
        project.revision = 1;
        export(&project)?;
        Ok(Self {
            project,
            undo: VecDeque::new(),
            redo: Vec::new(),
        })
    }
    /// Only the new contribution can be offered for further remixing.
    pub fn offer_cc0(&mut self) {
        let mut next = self.project.clone();
        // Replacing "Unspecified" with this shorter claim always fits.
        next.lineage.last_mut().unwrap().license = "CC0-1.0".into();
        self.record(next);
    }
    // History holds validated snapshots of this fork only, never the source
    // project or a preview Session. Failed edits and no-ops preserve redo.
    fn record(&mut self, next: Project) {
        if next == self.project {
            return;
        }
        self.redo.clear();
        if self.undo.len() == MAX_HISTORY {
            self.undo.pop_front();
        }
        self.undo
            .push_back(std::mem::replace(&mut self.project, next));
    }
    pub fn undo(&mut self) -> Result<(), String> {
        let previous = self.undo.pop_back().ok_or("nothing to undo")?;
        self.redo
            .push(std::mem::replace(&mut self.project, previous));
        Ok(())
    }
    pub fn redo(&mut self) -> Result<(), String> {
        let next = self.redo.pop().ok_or("nothing to redo")?;
        self.undo
            .push_back(std::mem::replace(&mut self.project, next));
        Ok(())
    }
    fn commit(&mut self, next: Project) -> Result<(), String> {
        // A compact input near the size limit may not fit the exported format.
        export(&next)?;
        self.record(next);
        Ok(())
    }
    pub fn add_control(&mut self, control: Control) -> Result<(), String> {
        let mut next = self.project.clone();
        next.controls.push(control);
        self.commit(next)
    }
    fn control_index(&self, id: &str) -> Result<usize, String> {
        self.project
            .controls
            .iter()
            .position(|c| c.id() == id)
            .ok_or_else(|| "control not found".into())
    }
    pub fn remove_control(&mut self, id: &str) -> Result<(), String> {
        let mut next = self.project.clone();
        next.controls.remove(self.control_index(id)?);
        self.commit(next)
    }
    /// Positions in the rendered project start at 1.
    pub fn move_control(&mut self, id: &str, position: usize) -> Result<(), String> {
        if !(1..=self.project.controls.len()).contains(&position) {
            return Err("position outside project".into());
        }
        let mut next = self.project.clone();
        let control = next.controls.remove(self.control_index(id)?);
        next.controls.insert(position - 1, control);
        self.commit(next)
    }
    pub fn set_appearance(&mut self, title: &str, accent: &str) -> Result<(), String> {
        let mut next = self.project.clone();
        next.title = title.into();
        next.accent = accent.into();
        self.commit(next)
    }
    pub fn set_label(&mut self, id: &str, value: &str) -> Result<(), String> {
        let mut next = self.project.clone();
        match next.controls.iter_mut().find(|c| c.id() == id) {
            Some(Control::Text { label, .. })
            | Some(Control::Counter { label, .. })
            | Some(Control::Poll { label, .. }) => *label = value.into(),
            None => return Err("control not found".into()),
        }
        self.commit(next)
    }
    pub fn set_counter_step(&mut self, id: &str, step: i32) -> Result<(), String> {
        let mut next = self.project.clone();
        match next.controls.iter_mut().find(|c| c.id() == id) {
            Some(Control::Counter { step: s, .. }) => *s = step,
            _ => return Err("counter not found".into()),
        }
        self.commit(next)
    }
    pub fn set_poll_options(&mut self, id: &str, options: Vec<String>) -> Result<(), String> {
        let mut next = self.project.clone();
        match next.controls.iter_mut().find(|c| c.id() == id) {
            Some(Control::Poll { options: o, .. }) => *o = options,
            _ => return Err("poll not found".into()),
        }
        self.commit(next)
    }
    pub fn set_poll_title(&mut self, id: &str, title: &str) -> Result<(), String> {
        let mut next = self.project.clone();
        match next.controls.iter_mut().find(|c| c.id() == id) {
            Some(Control::Poll { label, .. }) => *label = title.into(),
            _ => return Err("poll not found".into()),
        }
        self.commit(next)
    }
    pub fn project(&self) -> &Project {
        &self.project
    }
    pub fn preview(&self) -> Result<Session, String> {
        Session::new(&self.project)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Increment {
        control: String,
    },
    Vote {
        control: String,
        participant: String,
        option: usize,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewControl {
    pub id: String,
    pub label: String,
    pub value: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub title: String,
    pub accent: String,
    pub controls: Vec<ViewControl>,
}

/// Local reducer. The host supplies scoped actor names and transports edits separately.
pub struct Session {
    project: Project,
    counters: BTreeMap<String, i32>,
    votes: BTreeMap<(String, String), usize>,
    actions: usize,
}
impl Session {
    pub fn new(project: &Project) -> Result<Self, String> {
        project.validate()?;
        Ok(Self {
            project: project.clone(),
            counters: BTreeMap::new(),
            votes: BTreeMap::new(),
            actions: 0,
        })
    }
    pub fn apply(&mut self, action: Action) -> Result<(), String> {
        if self.actions >= MAX_ACTIONS {
            return Err("action limit reached".into());
        }
        match action {
            Action::Increment { control } => {
                let step = match self.project.controls.iter().find(|c| c.id() == control) {
                    Some(Control::Counter { step, .. }) => *step,
                    _ => return Err("counter not found".into()),
                };
                let current = self.counters.get(&control).copied().unwrap_or(0);
                let next = current
                    .checked_add(step)
                    .filter(|n| *n <= MAX_COUNT)
                    .ok_or("counter limit reached")?;
                self.counters.insert(control, next);
            }
            Action::Vote {
                control,
                participant,
                option,
            } => {
                if !identifier(&participant) {
                    return Err("invalid synthetic participant".into());
                }
                match self.project.controls.iter().find(|c| c.id() == control) {
                    Some(Control::Poll { options, .. }) if option < options.len() => {}
                    _ => return Err("poll or option not found".into()),
                }
                self.votes.insert((control, participant), option);
            }
        }
        self.actions += 1;
        Ok(())
    }
    pub fn view(&self) -> View {
        let controls = self
            .project
            .controls
            .iter()
            .map(|c| {
                let value = match c {
                    Control::Text { .. } => String::new(),
                    Control::Counter { id, .. } => {
                        self.counters.get(id).copied().unwrap_or(0).to_string()
                    }
                    Control::Poll { id, options, .. } => options
                        .iter()
                        .enumerate()
                        .map(|(i, name)| {
                            let n = self
                                .votes
                                .iter()
                                .filter(|((poll, _), choice)| poll == id && **choice == i)
                                .count();
                            format!("{name}: {n}")
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                };
                ViewControl {
                    id: c.id().into(),
                    label: c.label().into(),
                    value,
                }
            })
            .collect();
        View {
            title: self.project.title.clone(),
            accent: self.project.accent.clone(),
            controls,
        }
    }
}

/// A provider-independent local builder; it cannot supply executable code or capabilities.
pub trait SyntheticBuilder {
    fn build(&self) -> Project;
}

pub fn bundled_project() -> Project {
    Project {
        version: 2,
        id: "community-poll".into(),
        revision: 1,
        parent: None,
        title: "Community poll".into(),
        accent: "#336699".into(),
        lineage: vec![Attribution {
            project: "community-poll".into(),
            revision: 1,
            author: "iarsee Studio contributors".into(),
            license: "CC0-1.0".into(),
            source: "bundled:community-poll-v1".into(),
        }],
        controls: vec![
            Control::Text {
                id: "hello".into(),
                label: "Hello, participants!".into(),
            },
            Control::Counter {
                id: "counter".into(),
                label: "Cheers".into(),
                step: 1,
            },
            Control::Poll {
                id: "poll".into(),
                label: "Choose a topic".into(),
                options: vec!["Art".into(), "Science".into()],
            },
        ],
    }
}
