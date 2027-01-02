use crate::{BundledTemplate, Error, Panel, PixelBoard, SharedSuggestions, Template, Theme};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fmt};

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

/// Standalone palette indices in row-major order: `pixels[y][x]`.
pub type SpritePixels = [[u8; PixelBoard::SIDE]; PixelBoard::SIDE];

/// Safe to display without including any input text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpriteError {
    TooLarge,
    InvalidDocument,
    UnsupportedVersion,
    InvalidColor,
}

impl fmt::Display for SpriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "sprite exceeds the byte limit",
            Self::InvalidDocument => "invalid sprite document",
            Self::UnsupportedVersion => "unsupported sprite version",
            Self::InvalidColor => "sprite color outside the palette",
        })
    }
}

impl std::error::Error for SpriteError {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpriteDocument {
    version: u32,
    pixels: SpritePixels,
}

impl SpriteDocument {
    const VERSION: u32 = 1;

    fn validate(&self) -> Result<(), SpriteError> {
        if self.version != Self::VERSION {
            return Err(SpriteError::UnsupportedVersion);
        }
        if self
            .pixels
            .iter()
            .flatten()
            .any(|&c| c >= PixelBoard::PALETTE_SIZE)
        {
            return Err(SpriteError::InvalidColor);
        }
        Ok(())
    }
}

impl PixelBoard {
    /// Allows whitespace around a 16×16 grid. Hosts can cap reads at this limit plus one.
    pub const MAX_SPRITE_BYTES: usize = 4096;

    /// Encode only the version and numeric palette indices of a personal drawing.
    pub fn export_sprite_json(pixels: &SpritePixels) -> Result<Vec<u8>, SpriteError> {
        let sprite = SpriteDocument {
            version: SpriteDocument::VERSION,
            pixels: *pixels,
        };
        sprite.validate()?;
        let bytes = serde_json::to_vec(&sprite).map_err(|_| SpriteError::InvalidDocument)?;
        if bytes.len() > Self::MAX_SPRITE_BYTES {
            return Err(SpriteError::TooLarge);
        }
        Ok(bytes)
    }

    /// Validate a standalone drawing for preview without modifying any editor state.
    pub fn import_sprite_json(bytes: &[u8]) -> Result<SpritePixels, SpriteError> {
        if bytes.len() > Self::MAX_SPRITE_BYTES {
            return Err(SpriteError::TooLarge);
        }
        // Serde also accepts positional arrays for structs; require a named JSON object.
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(SpriteError::InvalidDocument);
        }
        let sprite: SpriteDocument =
            serde_json::from_slice(bytes).map_err(|_| SpriteError::InvalidDocument)?;
        sprite.validate()?;
        Ok(sprite.pixels)
    }
}
