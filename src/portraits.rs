//! Small, deliberately pixel-aligned character portraits.
use gpui_kit::*;

// . transparent, o outline, b body, s shadow, h highlight, a accent, w eye.
// Each sprite occupies a 12 by 12 grid; compact portraits leave a two-pixel
// margin, while spacious portraits draw each source pixel as a 2 by 2 block.
const SPRITES: [[&str; 12]; 12] = [
    // Cat
    [
        "............",
        ".oo......oo.",
        ".obo....obo.",
        ".obboooobbo.",
        ".obbbbbbbbo.",
        "obbhbbhbbbbo",
        "obowbbowbbbo",
        "obbbabbbbsbo",
        ".obboobbsbo.",
        "..osbbbbso..",
        "...oooooo...",
        "............",
    ],
    // Frog
    [
        "............",
        "..ooo..ooo..",
        ".obwo..obwo.",
        ".obwoooobwo.",
        ".obbbbbbbbbo",
        "obbhbbbbbbbo",
        "obbbbbbbbbbo",
        "obboaaaobbbo",
        ".obboooobsbo",
        "..osbbbbso..",
        "...oooooo...",
        "............",
    ],
    // Robot
    [
        ".....oo.....",
        ".....ao.....",
        "..ooooooo...",
        ".osbbbbbo...",
        "oobhhhhbboo.",
        "oobowwobboo.",
        "oobowwobboo.",
        "oobbbbbbsbo.",
        ".osboooosbo.",
        ".osbaaaasbo.",
        "..oooooooo..",
        "............",
    ],
    // Ghost
    [
        "............",
        "....oooo....",
        "..oohhhhoo..",
        ".ohhhhhhhho.",
        ".ohowhhowho.",
        "ohhowhhowhho",
        "ohhhhhahhhho",
        "ohhhhhohhhho",
        "ohhhsssshhho",
        "ohhosoosohho",
        ".oo..oo..oo.",
        "............",
    ],
    // Alien
    [
        "..oo....oo..",
        "...oo..oo...",
        "....oooo....",
        "..oobbbboo..",
        ".obbhbbbbbo.",
        "obowwbbowwbo",
        "obowwbbowwbo",
        ".obbbbbbbbo.",
        "..obbaabso..",
        "...osssso...",
        "...oo..oo...",
        "............",
    ],
    // Owl
    [
        ".oo......oo.",
        ".obo....obo.",
        ".obboooobbo.",
        ".obbbbbbbbo.",
        "obowwbbowwbo",
        "obowwbbowwbo",
        "obbbbaabbbbo",
        "obssbaabssbo",
        ".obshhhhsbo.",
        ".osshhhhsso.",
        "..oo.oo.oo..",
        "............",
    ],
    // Fox
    [
        "oo........oo",
        "obo......obo",
        "obbo....obbo",
        "obbbsooosbbo",
        ".obbbbbbbbo.",
        ".obowbbowbo.",
        ".obbhbbhbbo.",
        "..ohhaahho..",
        "...ohhoo....",
        "....oo......",
        "...oooo.....",
        "............",
    ],
    // Astronaut
    [
        "............",
        "...oooooo...",
        "..ohhhhhho..",
        ".ohhaaaahho.",
        ".ohawwwwaho.",
        "ohhawwwwahho",
        "ohhaaaaashho",
        ".ohssssssho.",
        "..ohhhhhho..",
        ".oobbaabboo.",
        ".obbbssbbbo.",
        "..oooooooo..",
    ],
    // Bunny
    [
        "..oo....oo..",
        ".ohbo..obho.",
        ".ohbo..obho.",
        ".ohboooobho.",
        "..obbbbbbo..",
        ".obbhbbhbbo.",
        "obowwbbowwbo",
        "obbbbaabbbbo",
        ".obbhhhhbo..",
        "..osbbbbso..",
        "...oooooo...",
        "............",
    ],
    // Mushroom
    [
        "............",
        "...oooooo...",
        "..obbhhbbo..",
        ".obbhhbbbbo.",
        "obbbbbbhhbbo",
        "obbhhbbhhbbo",
        "osbbbbbbbbso",
        ".oooooooooo.",
        "...ohwwho...",
        "...ohhhho...",
        "....oooo....",
        "............",
    ],
    // Penguin
    [
        "............",
        "...oooooo...",
        "..osbbbbso..",
        ".osbhhhhbso.",
        ".obhowwohbo.",
        "obbhbaabhbbo",
        "obbhhaaahbbo",
        "osbhhhhhsbso",
        ".osbhhhhso..",
        "..ossssso...",
        "..aa....aa..",
        "............",
    ],
    // Dragon
    [
        ".oo..oo..oo.",
        ".obo.aa.obo.",
        ".obboooobbo.",
        "obbbbbbbbbbo",
        "obowbbowbbbo",
        "obbbbbbbbsbo",
        ".obbaaaabsbo",
        "..obhhhsso..",
        "...osssso...",
        "..oo.oo.oo..",
        ".oa......ao.",
        "............",
    ],
];

fn mix(a: Rgba, b: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: a.a + (b.a - a.a) * amount,
    }
}

/// Fixed local-only palette; zero is transparent.
pub const CUSTOM_COLORS: [u32; 8] = [
    0x20233a, 0xf6e9d1, 0xf2c475, 0x63c8bd, 0xe88d80, 0x9bbfe8, 0xc2a6db, 0x89bc86,
];
pub const PORTRAIT_SIDE: usize = 12;
pub const PORTRAIT_PIXELS: usize = PORTRAIT_SIDE * PORTRAIT_SIDE;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Portrait {
    pub pixels: Vec<u8>,
}

impl Portrait {
    pub fn blank() -> Self {
        Self {
            pixels: vec![0; PORTRAIT_PIXELS],
        }
    }

    pub fn valid(&self) -> bool {
        self.pixels.len() == PORTRAIT_PIXELS
            && self
                .pixels
                .iter()
                .all(|&p| usize::from(p) <= CUSTOM_COLORS.len())
    }
}

/// Render an optional local override, retaining the original generated portrait
/// when the override is missing or invalid. Nicknames are not identities.
pub fn avatar_with_custom(
    nick: &str,
    t: &crate::theme::Theme,
    compact: bool,
    custom: Option<&Portrait>,
) -> AnyElement {
    let Some(custom) = custom.filter(|p| p.valid()) else {
        return avatar(nick, t, compact).into_any_element();
    };
    let pixels = custom.pixels.clone();
    let side = if compact { 16.0 } else { 24.0 };
    let pixel = if compact { 1.0 } else { 2.0 };
    let margin = if compact { 2.0 } else { 0.0 };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for (index, &value) in pixels.iter().enumerate() {
                    let Some(color) = value
                        .checked_sub(1)
                        .and_then(|i| CUSTOM_COLORS.get(i as usize))
                    else {
                        continue;
                    };
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(
                                bounds.origin.x
                                    + px(margin + (index % PORTRAIT_SIDE) as f32 * pixel),
                                bounds.origin.y
                                    + px(margin + (index / PORTRAIT_SIDE) as f32 * pixel),
                            ),
                            size: size(px(pixel), px(pixel)),
                        },
                        rgb(*color),
                    ));
                }
            });
        },
    )
    .w(px(side))
    .h(px(side))
    .flex_shrink_0()
    .into_any_element()
}

pub fn avatar(
    nick: &str,
    t: &crate::theme::Theme,
    compact: bool,
) -> impl gpui_kit::IntoElement + use<> {
    // FNV-1a, rather than DefaultHasher, keeps identities stable across runs.
    let hash = nick.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x100000001b3)
    });
    let sprite = &SPRITES[(hash % SPRITES.len() as u64) as usize];
    let base = rgb(t
        .nicks
        .get(((hash >> 16) as usize) % t.nicks.len().max(1))
        .copied()
        .unwrap_or(t.accent));
    let other = rgb(t
        .nicks
        .get(((hash >> 32) as usize) % t.nicks.len().max(1))
        .copied()
        .unwrap_or(t.secondary));
    let ink = rgb(0x20233a);
    let palette = [
        ink,
        mix(base, rgb(0xffffff), 0.12),
        mix(base, ink, 0.38),
        mix(base, rgb(0xffffff), 0.68),
        mix(other, rgb(0xffffff), 0.30),
        rgb(0xffffff),
    ];
    let side = if compact { 16.0 } else { 24.0 };
    let pixel = if compact { 1.0 } else { 2.0 };
    let margin = if compact { 2.0 } else { 0.0 };

    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for (y, row) in sprite.iter().enumerate() {
                    for (x, cell) in row.bytes().take(12).enumerate() {
                        let color = match cell {
                            b'o' => palette[0],
                            b'b' => palette[1],
                            b's' => palette[2],
                            b'h' => palette[3],
                            b'a' => palette[4],
                            b'w' => palette[5],
                            _ => continue,
                        };
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(
                                    bounds.origin.x + px(margin + x as f32 * pixel),
                                    bounds.origin.y + px(margin + y as f32 * pixel),
                                ),
                                size: size(px(pixel), px(pixel)),
                            },
                            color,
                        ));
                    }
                }
            });
        },
    )
    .w(px(side))
    .h(px(side))
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::{CUSTOM_COLORS, Portrait};

    #[test]
    fn custom_portrait_validation() {
        let mut portrait = Portrait::blank();
        assert!(portrait.valid());
        portrait.pixels[0] = CUSTOM_COLORS.len() as u8;
        assert!(portrait.valid());
        portrait.pixels[0] += 1;
        assert!(!portrait.valid());
        portrait.pixels.pop();
        assert!(!portrait.valid());
    }
}
