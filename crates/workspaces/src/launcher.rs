use crate::{
    Application, Checklist, Layout, Panel, PersonalPreferences, PixelBoard, Template, Theme,
    Widget, Workspace, WorkspaceId, WorkspaceManifest, MAX_PANELS_PER_REGION,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt};

#[path = "protected.rs"]
mod protected;
pub use protected::SEALED_BYTES;

/// Local model access only. No decision here authorizes a network or shared edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppReview {
    #[default]
    Pending,
    Enabled,
    Declined,
}

/// Logical pixels. The host should also clamp restored windows to available displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

impl WindowBounds {
    fn valid(self) -> bool {
        [self.x, self.y].iter().all(|n| n.unsigned_abs() <= 65_536)
            && (160..=16_384).contains(&self.width)
            && (100..=16_384).contains(&self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Primary(usize),
    Secondary(usize),
    Detached(WindowBounds),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub panel: Panel,
    pub placement: Placement,
    /// `None` for host chat and widgets.
    pub review: Option<AppReview>,
}

/// Host-rendered surfaces or access to a reviewed local tool.
pub enum Surface<'a> {
    Chat,
    Widget(Widget),
    PixelBoard(&'a mut PixelBoard),
    Checklist(&'a mut Checklist),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchError {
    Randomness,
    InvalidTemplate,
    MissingPanel,
    InvalidPlacement,
    ReviewRequired,
    Declined,
    ProtectedState,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Randomness => "workspace randomness unavailable",
            Self::InvalidTemplate => "invalid workspace template",
            Self::MissingPanel => "panel absent from workspace",
            Self::InvalidPlacement => "invalid panel index or window bounds",
            Self::ReviewRequired => "review this app before opening it",
            Self::Declined => "this app was declined",
            Self::ProtectedState => "workspace protection or validation failed",
        })
    }
}

impl std::error::Error for LaunchError {}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arrangement {
    docked: Layout,
    detached: Vec<(Panel, WindowBounds)>,
}

impl Arrangement {
    fn positions(&self) -> impl Iterator<Item = (Panel, Placement)> + '_ {
        self.docked
            .primary
            .iter()
            .enumerate()
            .map(|(i, &p)| (p, Placement::Primary(i)))
            .chain(
                self.docked
                    .secondary
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| (p, Placement::Secondary(i))),
            )
            .chain(
                self.detached
                    .iter()
                    .map(|&(p, b)| (p, Placement::Detached(b))),
            )
    }

    fn matches(&self, shared: &Layout) -> bool {
        self.docked.primary.len() <= MAX_PANELS_PER_REGION
            && self.docked.secondary.len() <= MAX_PANELS_PER_REGION
            && self.detached.iter().all(|(_, b)| b.valid())
            && self.positions().count() == shared.panels().count()
            && shared
                .panels()
                .all(|p| self.positions().any(|(q, _)| *p == q))
    }
}

/// One local workspace. Review each app after creation, duplication or restore.
/// The underlying models are accessible only through `launch`.
pub struct Launcher {
    workspace: Workspace,
    arrangement: Arrangement,
    reviews: HashMap<Application, AppReview>,
}

impl Launcher {
    /// Call after showing the template and obtaining the user's import decision.
    pub fn new(template: &Template) -> Result<Self, LaunchError> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| LaunchError::Randomness)?;
        let id = WorkspaceId::new(bytes).map_err(|_| LaunchError::Randomness)?;
        Ok(Self {
            workspace: Workspace::create(id, template),
            arrangement: Arrangement {
                docked: template.shared().layout.clone(),
                detached: Vec::new(),
            },
            reviews: HashMap::new(),
        })
    }

    pub fn import_json(bytes: &[u8]) -> Result<Self, LaunchError> {
        let template = Template::import_json(bytes).map_err(|_| LaunchError::InvalidTemplate)?;
        Self::new(&template)
    }

    pub fn export_json(&self) -> Result<Vec<u8>, crate::Error> {
        self.manifest().template().export_json()
    }

    /// Only shared suggestions cross this boundary.
    pub fn duplicate(&self) -> Result<Self, LaunchError> {
        let copy = Self::new(&self.manifest().template())?;
        if copy.manifest().id() == self.manifest().id() {
            return Err(LaunchError::Randomness);
        }
        Ok(copy)
    }

    pub fn manifest(&self) -> &WorkspaceManifest {
        self.workspace.manifest()
    }

    pub fn preferences(&self) -> &PersonalPreferences {
        &self.workspace.preferences
    }

    pub fn preferences_mut(&mut self) -> &mut PersonalPreferences {
        &mut self.workspace.preferences
    }

    pub fn effective_theme(&self) -> Theme {
        self.workspace.effective_theme()
    }

    /// Replace shared suggestions after review. Keep personal choices and app data.
    /// A changed panel set requires a new arrangement. Re-review all apps on change.
    pub fn update_shared(&mut self, template: &Template) -> Result<(), crate::Error> {
        let old = self.manifest().revision();
        let following = self.arrangement.docked == self.manifest().shared().layout;
        self.workspace.reset(template)?;
        if self.manifest().revision() != old {
            self.reviews.clear();
            if following || !self.arrangement.matches(&template.shared().layout) {
                self.reset_layout();
            }
        }
        Ok(())
    }

    pub fn reset_layout(&mut self) {
        self.arrangement.docked = self.manifest().shared().layout.clone();
        self.arrangement.detached.clear();
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        self.arrangement
            .positions()
            .map(|(panel, placement)| Entry {
                panel,
                placement,
                review: match panel {
                    Panel::Application(app) => {
                        Some(self.reviews.get(&app).copied().unwrap_or_default())
                    }
                    _ => None,
                },
            })
    }

    /// Move, detach, resize, or re-dock. The index is in the destination after
    /// removal. Rejected operations leave the previous arrangement intact.
    pub fn place(&mut self, panel: Panel, to: Placement) -> Result<(), LaunchError> {
        if !self
            .manifest()
            .shared()
            .layout
            .panels()
            .any(|p| *p == panel)
        {
            return Err(LaunchError::MissingPanel);
        }
        let mut next = self.arrangement.clone();
        next.docked.primary.retain(|p| *p != panel);
        next.docked.secondary.retain(|p| *p != panel);
        next.detached.retain(|(p, _)| *p != panel);
        match to {
            Placement::Detached(bounds) => next.detached.push((panel, bounds)),
            Placement::Primary(i) | Placement::Secondary(i) => {
                let target = if matches!(to, Placement::Primary(_)) {
                    &mut next.docked.primary
                } else {
                    &mut next.docked.secondary
                };
                if i > target.len() {
                    return Err(LaunchError::InvalidPlacement);
                }
                target.insert(i, panel);
            }
        }
        if !next.matches(&self.manifest().shared().layout) {
            return Err(LaunchError::InvalidPlacement);
        }
        self.arrangement = next;
        Ok(())
    }

    /// Change one decision, including revocation. No shared permissions are granted.
    pub fn review(&mut self, app: Application, decision: AppReview) -> Result<(), LaunchError> {
        if !self.workspace.has_application(app) {
            return Err(LaunchError::MissingPanel);
        }
        self.reviews.insert(app, decision);
        Ok(())
    }

    pub fn launch(&mut self, panel: Panel) -> Result<Surface<'_>, LaunchError> {
        let entry = self
            .entries()
            .find(|entry| entry.panel == panel)
            .ok_or(LaunchError::MissingPanel)?;
        match entry.review {
            Some(AppReview::Pending) => return Err(LaunchError::ReviewRequired),
            Some(AppReview::Declined) => return Err(LaunchError::Declined),
            _ => {}
        }
        Ok(match panel {
            Panel::Chat => Surface::Chat,
            Panel::Widget(widget) => Surface::Widget(widget),
            Panel::Application(Application::PixelBoard) => {
                Surface::PixelBoard(&mut self.workspace.pixel_board)
            }
            Panel::Application(Application::Checklist) => {
                Surface::Checklist(&mut self.workspace.checklist)
            }
        })
    }
}
