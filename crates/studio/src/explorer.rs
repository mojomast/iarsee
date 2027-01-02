//! Read-only navigation and authoring advice for a validated Studio snapshot.
use crate::{Attribution, Control, MAX_CONTROLS, MAX_TEXT, Project};
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct Explorer<'a> {
    project: &'a Project,
}

/// Existing presentation values and attribution claims. Sources are unverified
/// text; Studio v2 has no external asset collection to load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assets<'a> {
    pub title: &'a str,
    pub accent: &'a str,
    pub lineage: &'a [Attribution],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// One-based, as in [`crate::Editor::move_control`]. After edits, locate
    /// the control again by ID in a fresh explorer.
    pub position: usize,
    pub control: &'a Control,
}

/// At most one label hint and one poll hint per control.
pub const MAX_DIAGNOSTICS: usize = 2 * MAX_CONTROLS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic<'a> {
    pub entry: Entry<'a>,
    pub hint: &'static str,
}

impl<'a> Explorer<'a> {
    pub fn new(project: &'a Project) -> Result<Self, String> {
        // Bound the uniqueness set built by validate even for direct inputs.
        for control in project.controls.iter().take(MAX_CONTROLS) {
            if let Control::Poll { options, .. } = control {
                if options.len() > 8 || options.iter().any(|o| o.len() > MAX_TEXT) {
                    return Err("invalid poll options".into());
                }
            }
        }
        project.validate()?;
        Ok(Self { project })
    }

    pub fn assets(&self) -> Assets<'a> {
        Assets {
            title: &self.project.title,
            accent: &self.project.accent,
            lineage: &self.project.lineage,
        }
    }

    pub fn controls(&self) -> impl ExactSizeIterator<Item = Entry<'a>> {
        self.project
            .controls
            .iter()
            .enumerate()
            .map(|(index, control)| Entry {
                position: index + 1,
                control,
            })
    }

    /// Substring search using Unicode lowercase, without normalization.
    /// A blank query returns all controls in display order.
    pub fn search(&self, query: &str) -> impl Iterator<Item = Entry<'a>> {
        let query = query.trim().to_lowercase();
        self.controls().filter(move |entry| {
            let contains = |s: &str| s.to_lowercase().contains(&query);
            query.is_empty()
                || contains(entry.control.id())
                || contains(entry.control.label())
                || matches!(entry.control, Control::Poll { options, .. }
                    if options.iter().any(|option| contains(option)))
        })
    }

    /// Advisory only. Flag later occurrences of similar labels and flag each
    /// ambiguous poll once, even when several choices look alike.
    pub fn diagnostics(&self) -> Vec<Diagnostic<'a>> {
        let mut hints = Vec::new();
        let mut labels = BTreeSet::new();
        for entry in self.controls() {
            if !labels.insert(entry.control.label().trim().to_lowercase()) {
                hints.push(Diagnostic {
                    entry,
                    hint: "Change this label to distinguish it from an earlier control.",
                });
            }
            if let Control::Poll { options, .. } = entry.control {
                let mut seen = BTreeSet::new();
                if options
                    .iter()
                    .any(|o| !seen.insert(o.trim().to_lowercase()))
                {
                    hints.push(Diagnostic {
                        entry,
                        hint: "Give poll choices distinct wording beyond capitalization or surrounding spaces.",
                    });
                }
            }
        }
        hints
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundled_project;

    #[test]
    fn maps_snapshot_and_preserves_positions_through_search() {
        let mut project = bundled_project();
        project.controls[2] = Control::Poll {
            id: "pick_topic".into(),
            label: "Été à Montréal".into(),
            options: vec!["Café ☕".into(), "東京".into()],
        };
        let explorer = Explorer::new(&project).unwrap();
        let assets = explorer.assets();
        assert_eq!(assets.title, project.title);
        assert_eq!(assets.accent, project.accent);
        assert_eq!(assets.lineage, project.lineage.as_slice());
        assert!(explorer.diagnostics().is_empty());
        assert!(
            explorer
                .search("  ")
                .map(|e| e.control)
                .eq(&project.controls)
        );
        for query in [" TOPIC ", "été", "CAFÉ", "☕", "京"] {
            assert!(explorer.search(query).eq([Entry {
                position: 3,
                control: &project.controls[2],
            }]));
        }
        assert_eq!(explorer.search("absent").count(), 0);
    }

    #[test]
    fn valid_but_ambiguous_controls_get_bounded_targeted_advice() {
        let mut project = bundled_project();
        project.controls = (0..MAX_CONTROLS)
            .map(|i| Control::Poll {
                id: format!("poll_{i}"),
                label: if i == 0 { "Été" } else { " été " }.into(),
                options: vec!["Sí".into(), "SÍ".into(), " sí ".into()],
            })
            .collect();
        let hints = Explorer::new(&project).unwrap().diagnostics();
        assert_eq!(hints.len(), MAX_DIAGNOSTICS - 1);
        assert_eq!(hints[0].entry.position, 1);
        assert!(hints[0].hint.contains("choices"));
        assert_eq!(hints[1].entry.control.id(), "poll_1");
        assert!(hints[1].hint.contains("label"));
        assert_eq!(hints.last().unwrap().entry.position, MAX_CONTROLS);
    }

    #[test]
    fn rejects_invalid_snapshots_before_exposing_entries() {
        let mut project = bundled_project();
        project.controls.push(project.controls[0].clone());
        assert!(Explorer::new(&project).is_err());
        project.controls = vec![Control::Poll {
            id: "pick".into(),
            label: "Pick".into(),
            options: (0..9).map(|i| i.to_string()).collect(),
        }];
        assert!(Explorer::new(&project).is_err());
    }
}
