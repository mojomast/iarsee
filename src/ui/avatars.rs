//! Local decorative nick portraits. Never sent to a server or used for identity.
use super::*;
use crate::portraits::{CUSTOM_COLORS, PORTRAIT_PIXELS, PORTRAIT_SIDE, Portrait};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Read};

const FILE: &str = "nick-avatars.json";
const MAX_BYTES: usize = 256 * 1024;
const MAX_PORTRAITS: usize = 256;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Load,
    Color(u8),
    Pixel(usize),
    Clear,
    Apply,
    Remove,
    Save,
}

fn nick_key(nick: &str) -> Option<String> {
    let nick = nick.trim();
    if nick.is_empty()
        || nick.len() > 128
        || nick.chars().any(char::is_whitespace)
        || nick.chars().any(char::is_control)
    {
        return None;
    }
    Some(nick.to_ascii_lowercase())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    portraits: BTreeMap<String, Portrait>,
}

impl Saved {
    fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("Avatar file is too large.".into());
        }
        let saved: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if saved.version != 1
            || saved.portraits.len() > MAX_PORTRAITS
            || saved.portraits.iter().any(|(nick, portrait)| {
                nick_key(nick).as_deref() != Some(nick.as_str()) || !portrait.valid()
            })
        {
            return Err("Avatar file contains invalid designs.".into());
        }
        Ok(saved)
    }
}

fn load_saved() -> Result<BTreeMap<String, Portrait>, String> {
    let path = crate::platform::data_dir().join(FILE);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e.to_string()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("Avatar file must be a regular file.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(Saved::decode(&bytes)?.portraits)
}

fn save_designs(portraits: &BTreeMap<String, Portrait>) -> Result<(), String> {
    let bytes = serde_json::to_vec(&Saved {
        version: 1,
        portraits: portraits.clone(),
    })
    .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Avatar file is too large.".into());
    }
    let dir = crate::platform::data_dir();
    crate::platform::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(FILE);
    match fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            return Err("Avatar file must be a regular file.".into());
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    fs::write(path, bytes).map_err(|e| e.to_string())
}

pub(super) struct Avatars {
    nick: Entity<InputState>,
    designs: BTreeMap<String, Portrait>,
    target: Option<String>,
    draft: Portrait,
    color: u8,
    status: String,
    load_failed: bool,
}

impl Avatars {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let nick = cx.new(|cx| InputState::new(window, cx).placeholder("Nickname"));
        let (designs, status, load_failed) = match load_saved() {
            Ok(designs) => (
                designs,
                "Local decoration only · load a nickname to begin.".into(),
                false,
            ),
            Err(e) => (
                BTreeMap::new(),
                format!("Could not load saved portraits: {e}"),
                true,
            ),
        };
        Self {
            nick,
            designs,
            target: None,
            draft: Portrait::blank(),
            color: 3,
            status,
            load_failed,
        }
    }

    /// Render hooks should use this lookup, including for the local user's nick.
    pub(super) fn get(&self, nick: &str) -> Option<&Portrait> {
        self.designs.get(&nick_key(nick)?)
    }
}

impl Iarsee {
    pub(super) fn open_avatars(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub(super) fn avatar_action(
        &mut self,
        action: Action,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let avatars = &mut self.avatars;
        match action {
            Action::Load => match nick_key(&avatars.nick.read(cx).value()) {
                Some(nick) => {
                    avatars.draft = avatars
                        .designs
                        .get(&nick)
                        .cloned()
                        .unwrap_or_else(Portrait::blank);
                    avatars.target = Some(nick.clone());
                    avatars.status = format!("Editing {nick} · Apply previews, Save persists.");
                }
                None => {
                    avatars.status = "Enter a nickname without spaces (up to 128 bytes).".into()
                }
            },
            Action::Color(color) if usize::from(color) <= CUSTOM_COLORS.len() => {
                avatars.color = color
            }
            Action::Pixel(index) if index < PORTRAIT_PIXELS && avatars.target.is_some() => {
                avatars.draft.pixels[index] = avatars.color;
            }
            Action::Clear => {
                avatars.draft = Portrait::blank();
                avatars.status = "Draft cleared · Apply to preview.".into();
            }
            Action::Apply => {
                if let Some(nick) = &avatars.target {
                    if avatars.designs.len() >= MAX_PORTRAITS && !avatars.designs.contains_key(nick)
                    {
                        avatars.status = "The 256 portrait limit has been reached.".into();
                    } else {
                        avatars.designs.insert(nick.clone(), avatars.draft.clone());
                        avatars.status =
                            format!("Applied to {nick} for this session · Save to persist.");
                    }
                } else {
                    avatars.status = "Load a nickname first.".into();
                }
            }
            Action::Remove => {
                if let Some(nick) = &avatars.target {
                    avatars.designs.remove(nick);
                    avatars.draft = Portrait::blank();
                    avatars.status = format!("Removed {nick} for this session · Save to persist.");
                } else {
                    avatars.status = "Load a nickname first.".into();
                }
            }
            Action::Save => {
                avatars.status = if avatars.load_failed {
                    "Save blocked: existing portrait file could not be loaded. Preserve or repair it first.".into()
                } else {
                    match save_designs(&avatars.designs) {
                        Ok(()) => "Applied designs saved locally.".into(),
                        Err(e) => format!("Could not save portraits: {e}"),
                    }
                };
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn avatars_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let avatars = &self.avatars;
        let button = |id, label, action| {
            self.tap_plain(id, Choice::Avatar(action), cx)
                .px_3()
                .h(px(28.))
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.raised))
                .text_color(rgb(t.text))
                .child(label)
        };
        let colors = (0..=CUSTOM_COLORS.len()).map(|index| {
            self.tap_plain(
                ("avatar-color", index),
                Choice::Avatar(Action::Color(index as u8)),
                cx,
            )
            .w(px(25.))
            .h(px(25.))
            .border_1()
            .border_color(rgb(if avatars.color as usize == index {
                t.accent
            } else {
                t.border
            }))
            .bg(rgb(if index == 0 {
                t.surface
            } else {
                CUSTOM_COLORS[index - 1]
            }))
            .child(if index == 0 { "×" } else { "" })
        });
        let rows = (0..PORTRAIT_SIDE).map(|y| {
            row().flex_none().children((0..PORTRAIT_SIDE).map(move |x| {
                let index = y * PORTRAIT_SIDE + x;
                let value = avatars.draft.pixels[index];
                self.tap_plain(
                    ("avatar-pixel", index),
                    Choice::Avatar(Action::Pixel(index)),
                    cx,
                )
                .w(px(18.))
                .h(px(18.))
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(if value == 0 {
                    t.surface
                } else {
                    CUSTOM_COLORS[value as usize - 1]
                }))
            }))
        });
        col()
            .flex_none()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(
                        row()
                            .flex_1()
                            .px_2()
                            .bg(rgb(t.bg))
                            .child(Input::new(&avatars.nick).appearance(false)),
                    )
                    .child(button("avatar-load", "Load nick", Action::Load)),
            )
            .child(
                row()
                    .flex_none()
                    .gap_4()
                    .child(col().flex_none().children(rows))
                    .child(
                        col()
                            .flex_1()
                            .gap_3()
                            .child(tag(
                                avatars
                                    .target
                                    .clone()
                                    .unwrap_or_else(|| "Choose a nickname".into()),
                                t.accent,
                            ))
                            .child(row().gap_1().children(colors))
                            .child(
                                self.panel_note("Pick a color and click a pixel. Use × to erase."),
                            )
                            .child(
                                row()
                                    .gap_2()
                                    .child(button("avatar-clear", "Clear draft", Action::Clear))
                                    .child(button("avatar-remove", "Use default", Action::Remove)),
                            )
                            .child(
                                row()
                                    .gap_2()
                                    .child(button("avatar-apply", "Apply", Action::Apply))
                                    .child(button("avatar-save", "Save locally", Action::Save)),
                            ),
                    ),
            )
            .child(div().text_color(rgb(t.muted)).child(avatars.status.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn nick_keys_are_case_insensitive_and_reject_invalid_names() {
        assert_eq!(nick_key(" Alice ").as_deref(), Some("alice"));
        assert_eq!(nick_key("a b"), None);
        assert_eq!(nick_key(""), None);
        assert_eq!(nick_key(&"x".repeat(129)), None);
    }

    #[test]
    fn saved_designs_validate_before_use() {
        let mut designs = BTreeMap::new();
        designs.insert("alice".into(), Portrait::blank());
        let bytes = serde_json::to_vec(&Saved {
            version: 1,
            portraits: designs,
        })
        .unwrap();
        assert!(Saved::decode(&bytes).is_ok());
        assert!(Saved::decode(br#"{"version":1,"portraits":{"Alice":{"pixels":[]}}}"#).is_err());
        assert!(Saved::decode(br#"{"version":2,"portraits":{}}"#).is_err());
        assert!(Saved::decode(&vec![0; MAX_BYTES + 1]).is_err());
    }
}
