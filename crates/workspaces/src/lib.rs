//! Versioned workspace descriptions, portable templates, and local app models.
#![forbid(unsafe_code)]

mod apps;
mod bundled;
#[cfg(not(target_family = "wasm"))]
mod launcher;
mod personal;
mod portable;
pub mod resources;
pub mod space;

pub use apps::{Checklist, PixelBoard};
pub use bundled::BundledTemplate;
#[cfg(not(target_family = "wasm"))]
pub use launcher::{
    AppReview, Entry, LaunchError, Launcher, Placement, Surface, WindowBounds, SEALED_BYTES,
};
pub use personal::{PersonalLayout, WindowRect};
pub use portable::{RecipePosition, SpriteError, SpritePixels, WorkspaceRecipe};

use serde::{Deserialize, Deserializer, Serialize};
use std::{collections::HashSet, fmt, num::NonZeroU32};

pub const VERSION: u32 = 1;
pub const MAX_TEMPLATE_BYTES: usize = 8 * 1024;
pub const MAX_PANELS_PER_REGION: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
struct Version;

impl TryFrom<u32> for Version {
    type Error = &'static str;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if value == VERSION {
            Ok(Self)
        } else {
            Err("unsupported workspace schema version")
        }
    }
}

impl From<Version> for u32 {
    fn from(_: Version) -> Self {
        VERSION
    }
}

/// A nonzero opaque identifier supplied by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "[u8; 16]", into = "[u8; 16]")]
pub struct WorkspaceId([u8; 16]);

impl WorkspaceId {
    pub fn new(bytes: [u8; 16]) -> Result<Self, Error> {
        bytes.try_into()
    }
}

impl TryFrom<[u8; 16]> for WorkspaceId {
    type Error = Error;

    fn try_from(bytes: [u8; 16]) -> Result<Self, Self::Error> {
        if bytes == [0; 16] {
            return Err(Error::InvalidId);
        }
        Ok(Self(bytes))
    }
}

impl From<WorkspaceId> for [u8; 16] {
    fn from(id: WorkspaceId) -> Self {
        id.0
    }
}

/// Monotonic within a workspace; each new workspace starts at 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(NonZeroU32);

impl Revision {
    pub fn get(self) -> u32 {
        self.0.get()
    }

    fn next(self) -> Result<Self, Error> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or(Error::RevisionExhausted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Classic,
    Studio,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Application {
    PixelBoard,
    Checklist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Widget {
    ChannelList,
    MemberList,
}

/// A bundled help topic. The host resolves it to local content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    ChatHelp,
    PixelBoardHelp,
    ChecklistHelp,
}

/// A capability that an application may ask the host for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    EditSharedContent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionRequest {
    pub application: Application,
    pub permission: Permission,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    Chat,
    Application(Application),
    Widget(Widget),
}

/// Ordered panels within the main and secondary regions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub primary: Vec<Panel>,
    pub secondary: Vec<Panel>,
}

impl Layout {
    pub fn panels(&self) -> impl Iterator<Item = &Panel> {
        self.primary.iter().chain(&self.secondary)
    }
}

/// A shareable draft. `Template::new` validates it before use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSuggestions {
    pub layout: Layout,
    pub theme: Theme,
    pub resources: Vec<Resource>,
    pub permission_requests: Vec<PermissionRequest>,
}

impl SharedSuggestions {
    fn validate(&self) -> Result<(), Error> {
        if self.layout.primary.is_empty()
            || self.layout.primary.len() > MAX_PANELS_PER_REGION
            || self.layout.secondary.len() > MAX_PANELS_PER_REGION
            || self.resources.len() > 3
            || self.permission_requests.len() > 2
        {
            return Err(Error::InvalidSuggestions("collection size out of bounds"));
        }

        let mut panels = HashSet::new();
        let mut resources = HashSet::new();
        let mut requests = HashSet::new();
        if !self.layout.panels().all(|panel| panels.insert(panel))
            || !self
                .resources
                .iter()
                .all(|resource| resources.insert(resource))
            || !self
                .permission_requests
                .iter()
                .all(|request| requests.insert(request))
        {
            return Err(Error::InvalidSuggestions(
                "duplicate panel, resource, or permission request",
            ));
        }
        if self
            .permission_requests
            .iter()
            .any(|request| !panels.contains(&Panel::Application(request.application)))
        {
            return Err(Error::InvalidSuggestions(
                "permission request has no matching application",
            ));
        }
        Ok(())
    }
}

fn deserialize_suggestions<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<SharedSuggestions, D::Error> {
    let suggestions = SharedSuggestions::deserialize(deserializer)?;
    suggestions.validate().map_err(serde::de::Error::custom)?;
    Ok(suggestions)
}

/// Identified workspace metadata. Use `template()` for portable sharing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceManifest {
    version: Version,
    id: WorkspaceId,
    revision: Revision,
    #[serde(deserialize_with = "deserialize_suggestions")]
    shared: SharedSuggestions,
}

impl WorkspaceManifest {
    pub fn id(&self) -> WorkspaceId {
        self.id
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn shared(&self) -> &SharedSuggestions {
        &self.shared
    }

    /// Project the portable fields, dropping workspace identity and revision.
    pub fn template(&self) -> Template {
        Template {
            version: self.version,
            shared: self.shared.clone(),
        }
    }
}

/// A validated versioned document with no free-text or instance data fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    version: Version,
    #[serde(deserialize_with = "deserialize_suggestions")]
    shared: SharedSuggestions,
}

impl Template {
    pub fn new(shared: SharedSuggestions) -> Result<Self, Error> {
        shared.validate()?;
        Ok(Self {
            version: Version,
            shared,
        })
    }

    pub fn shared(&self) -> &SharedSuggestions {
        &self.shared
    }

    pub fn export_json(&self) -> Result<Vec<u8>, Error> {
        let json = serde_json::to_vec_pretty(self)?;
        if json.len() > MAX_TEMPLATE_BYTES {
            return Err(Error::TemplateTooLarge);
        }
        Ok(json)
    }

    /// Bound the input before decoding. The result is inert until the host uses it.
    pub fn import_json(json: &[u8]) -> Result<Self, Error> {
        if json.len() > MAX_TEMPLATE_BYTES {
            return Err(Error::TemplateTooLarge);
        }
        Ok(serde_json::from_slice(json)?)
    }
}

/// Local presentation choices; never part of template or manifest serialization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersonalPreferences {
    pub theme_override: Option<Theme>,
    pub compact: bool,
}

/// Low-level, inert local models. Use [`Launcher`] for reviewed native app access.
#[derive(Debug)]
pub struct Workspace {
    manifest: WorkspaceManifest,
    pub preferences: PersonalPreferences,
    pixel_board: PixelBoard,
    checklist: Checklist,
}

impl Workspace {
    pub fn create(id: WorkspaceId, template: &Template) -> Self {
        Self::from_manifest(WorkspaceManifest {
            version: template.version,
            id,
            revision: Revision(NonZeroU32::MIN),
            shared: template.shared.clone(),
        })
    }

    /// Restore metadata with fresh local preferences and app state.
    pub fn from_manifest(manifest: WorkspaceManifest) -> Self {
        Self {
            manifest,
            preferences: PersonalPreferences::default(),
            pixel_board: PixelBoard::default(),
            checklist: Checklist::default(),
        }
    }

    pub fn manifest(&self) -> &WorkspaceManifest {
        &self.manifest
    }

    pub fn effective_theme(&self) -> Theme {
        self.preferences
            .theme_override
            .unwrap_or(self.manifest.shared.theme)
    }

    /// Start a new workspace with the same shared suggestions and fresh local state.
    pub fn duplicate(&self, id: WorkspaceId) -> Result<Self, Error> {
        if id == self.manifest.id {
            return Err(Error::ReusedId);
        }
        Ok(Self::create(id, &self.manifest.template()))
    }

    /// Restore shared suggestions from a chosen template, retaining local state.
    pub fn reset(&mut self, template: &Template) -> Result<(), Error> {
        if self.manifest.shared != template.shared {
            let revision = self.manifest.revision.next()?;
            self.manifest.shared = template.shared.clone();
            self.manifest.revision = revision;
        }
        Ok(())
    }

    pub fn pixel_board(&self) -> Option<&PixelBoard> {
        self.has_application(Application::PixelBoard)
            .then_some(&self.pixel_board)
    }

    pub fn pixel_board_mut(&mut self) -> Option<&mut PixelBoard> {
        self.has_application(Application::PixelBoard)
            .then_some(&mut self.pixel_board)
    }

    pub fn checklist(&self) -> Option<&Checklist> {
        self.has_application(Application::Checklist)
            .then_some(&self.checklist)
    }

    pub fn checklist_mut(&mut self) -> Option<&mut Checklist> {
        self.has_application(Application::Checklist)
            .then_some(&mut self.checklist)
    }

    fn has_application(&self, application: Application) -> bool {
        self.manifest
            .shared
            .layout
            .panels()
            .any(|panel| *panel == Panel::Application(application))
    }
}

#[derive(Debug)]
pub enum Error {
    InvalidId,
    ReusedId,
    RevisionExhausted,
    InvalidSuggestions(&'static str),
    TemplateTooLarge,
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => f.write_str("workspace ID must be nonzero"),
            Self::ReusedId => f.write_str("duplication requires a different workspace ID"),
            Self::RevisionExhausted => f.write_str("workspace revision exhausted"),
            Self::InvalidSuggestions(message) => f.write_str(message),
            Self::TemplateTooLarge => write!(f, "template exceeds {MAX_TEMPLATE_BYTES} bytes"),
            Self::Json(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
