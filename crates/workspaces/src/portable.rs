use crate::{BundledTemplate, Error, Panel, SharedSuggestions, Template, Theme};
use std::collections::VecDeque;

/// A zero-based position in a shared layout, after removing the panel being moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipePosition {
    Primary(usize),
    Secondary(usize),
}

/// An inert editor for a v1 template. Only the current template is exported.
/// Preview all suggestions, including permission requests, before confirming a copy.
#[derive(Debug)]
pub struct WorkspaceRecipe {
    current: Template,
    history: VecDeque<Template>,
}

impl WorkspaceRecipe {
    /// Maximum number of successful changes that can be reverted in this editor.
    pub const HISTORY_LIMIT: usize = 32;

    pub fn from_preset(preset: BundledTemplate) -> Self {
        Self::from_template(preset.template())
    }

    /// To edit an existing workspace's shared defaults, pass `launcher.manifest().template()`.
    pub fn from_template(current: Template) -> Self {
        Self {
            current,
            history: VecDeque::new(),
        }
    }

    /// Parse a bounded v1 document without echoing untrusted field names or values.
    pub fn import_json(bytes: &[u8]) -> Result<Self, Error> {
        Template::import_json(bytes)
            .map(Self::from_template)
            .map_err(|error| match error {
                Error::Json(_) => Error::InvalidSuggestions("invalid workspace template"),
                other => other,
            })
    }

    pub fn export_json(&self) -> Result<Vec<u8>, Error> {
        self.current.export_json()
    }

    pub fn preview(&self) -> &SharedSuggestions {
        self.current.shared()
    }

    pub fn template(&self) -> &Template {
        &self.current
    }

    /// Returns true when the suggested theme changed.
    pub fn set_theme(&mut self, theme: Theme) -> Result<bool, Error> {
        let mut next = self.preview().clone();
        next.theme = theme;
        self.commit(next)
    }

    /// Move an existing panel within or between regions. The primary region must
    /// retain at least one panel. Returns true when the layout changed.
    pub fn move_panel(&mut self, panel: Panel, to: RecipePosition) -> Result<bool, Error> {
        let mut next = self.preview().clone();
        let layout = &mut next.layout;
        if !layout.panels().any(|p| *p == panel) {
            return Err(Error::InvalidSuggestions("panel absent from recipe"));
        }
        layout.primary.retain(|p| *p != panel);
        layout.secondary.retain(|p| *p != panel);
        let (region, index) = match to {
            RecipePosition::Primary(i) => (&mut layout.primary, i),
            RecipePosition::Secondary(i) => (&mut layout.secondary, i),
        };
        if index > region.len() {
            return Err(Error::InvalidSuggestions("invalid panel index"));
        }
        region.insert(index, panel);
        self.commit(next)
    }

    fn commit(&mut self, next: SharedSuggestions) -> Result<bool, Error> {
        if &next == self.preview() {
            return Ok(false);
        }
        let validated = Template::new(next)?;
        if self.history.len() == Self::HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history
            .push_back(std::mem::replace(&mut self.current, validated));
        Ok(true)
    }

    pub fn can_revert(&self) -> bool {
        !self.history.is_empty()
    }

    /// Undo the last change. Returns false if there are no remaining edits.
    pub fn revert(&mut self) -> bool {
        let Some(previous) = self.history.pop_back() else {
            return false;
        };
        self.current = previous;
        true
    }

    /// After confirmation, start a fresh workspace with independent, pending app reviews.
    #[cfg(not(target_family = "wasm"))]
    pub fn duplicate(&self) -> Result<crate::Launcher, crate::LaunchError> {
        crate::Launcher::new(&self.current)
    }
}
