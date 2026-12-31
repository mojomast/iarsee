//! Original indexed-pixel channel panoramas. The scenery is rasterized only
//! when the location, palette, season or device size changes.

use crate::theme::{Theme, VermontSeason};
use chrono::Datelike;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

const WIDTH: i32 = 176;
const HEIGHT: i32 = 39;
const FADE: i32 = 48;
const CACHE_LIMIT: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Mansfield,
    Burlington,
    Barre,
    Willoughby,
    Jay,
}

impl Place {
    fn for_channel(channel: &str) -> Self {
        for (name, place) in [
            ("#lounge", Self::Mansfield),
            ("#design", Self::Burlington),
            ("#rust", Self::Barre),
            ("#listening", Self::Willoughby),
            ("#hardware", Self::Jay),
        ] {
            if channel.eq_ignore_ascii_case(name) {
                return place;
            }
        }
        let hash = channel.bytes().fold(0_usize, |hash, byte| {
            hash.wrapping_mul(31)
                .wrapping_add(byte.to_ascii_lowercase().into())
        });
        [
            Self::Mansfield,
            Self::Burlington,
            Self::Barre,
            Self::Willoughby,
            Self::Jay,
        ][hash % 5]
    }
}

impl VermontSeason {
    fn local(self) -> Self {
        match self {
            Self::Auto => match chrono::Local::now().month() {
                3..=5 => Self::Spring,
                6..=8 => Self::Summer,
                9..=11 => Self::Autumn,
                _ => Self::Winter,
            },
            fixed => fixed,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scene {
    place: Place,
    season: VermontSeason,
    surface: u32,
    accent: u32,
    secondary: u32,
}

struct CachedScene {
    scene: Scene,
    width: u32,
    height: u32,
    image: Arc<RenderImage>,
}

thread_local! {
    static SCENES: RefCell<VecDeque<CachedScene>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn horizon(
    theme: &Theme,
    compact: bool,
    channel: &str,
    frame: Option<u64>,
) -> impl IntoElement {
    let scene = Scene {
        place: Place::for_channel(channel),
        season: theme.vermont_season.local(),
        surface: theme.surface,
        accent: theme.accent,
        secondary: theme.secondary,
    };
    let (width, height) = if compact { (246., 52.) } else { (352., 78.) };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            let device = |value: Pixels| (f32::from(value) * scale).round();
            let left = device(bounds.left());
            let top = device(bounds.top());
            let width = (device(bounds.right()) - left).max(1.) as u32;
            let height = (device(bounds.bottom()) - top).max(1.) as u32;
            let aligned = Bounds {
                origin: point(px(left / scale), px(top / scale)),
                size: size(px(width as f32 / scale), px(height as f32 / scale)),
            };
            let image = scene.image(width, height);
            let _ = window.paint_image(aligned, aligned, Default::default(), image, 0, false);
            let mut pixels = Overlay {
                window,
                bounds: aligned,
                width,
                height,
                scale,
            };
            scene.animate(&mut pixels, frame);
        },
    )
    .w(px(width))
    .h(px(height))
    .flex_shrink_0()
}

impl Scene {
    fn image(self, width: u32, height: u32) -> Arc<RenderImage> {
        SCENES.with_borrow_mut(|cache| {
            let entry = cache
                .iter()
                .position(|entry| {
                    entry.scene == self && entry.width == width && entry.height == height
                })
                .and_then(|index| cache.remove(index))
                .unwrap_or_else(|| {
                    let raster = self.draw();
                    // Resample to device pixels ourselves: GPUI's image sampler
                    // may interpolate when the window moves to a different DPI.
                    let buffer = RgbaImage::from_fn(width, height, |x, y| {
                        let col = (x * WIDTH as u32 / width) as usize;
                        let row = (y * HEIGHT as u32 / height) as usize;
                        let [_, r, g, b] = raster.0[row][col].to_be_bytes();
                        image::Rgba([b, g, r, 255])
                    });
                    CachedScene {
                        scene: self,
                        width,
                        height,
                        image: Arc::new(RenderImage::new([Frame::new(buffer)])),
                    }
                });
            let image = entry.image.clone();
            cache.push_front(entry);
            cache.truncate(CACHE_LIMIT);
            image
        })
    }
}

type Color = u32;
type Crest = &'static [(i32, i32)];

fn mix(a: Color, b: Color, amount: u8) -> Color {
    let [_, ar, ag, ab] = a.to_be_bytes();
    let [_, br, bg, bb] = b.to_be_bytes();
    let channel = |a, b| {
        let weight = u32::from(amount);
        ((u32::from(a) * (255 - weight) + u32::from(b) * weight + 127) / 255) as u8
    };
    u32::from_be_bytes([0, channel(ar, br), channel(ag, bg), channel(ab, bb)])
}

struct Colors {
    sky: [Color; 5],
    sun: Color,
    peaks: [Color; 3],
    forest: [Color; 3],
    water: [Color; 3],
    glint: Color,
}

impl Scene {
    fn colors(self) -> Colors {
        use VermontSeason::*;
        let (sky, sun, peaks, forest, water) = match self.season {
            Spring => (
                [0x283652, 0x414966, 0x655b78, 0x9b7786, 0xd39b90],
                0xffdfb8,
                [0x676580, 0x454f6a, 0xb6bec0],
                [0x19353b, 0x315d51, 0x659066],
                [0x304e5e, 0x4d7479, 0x7d9d95],
            ),
            Summer => (
                [0x192d43, 0x2f455b, 0x4b6573, 0x7c888b, 0xc1a295],
                0xffe0a2,
                [0x587485, 0x3c596b, 0x8b9fa4],
                [0x122f34, 0x28534b, 0x5c8264],
                [0x264856, 0x416b73, 0x779589],
            ),
            Autumn => (
                [0x322f4b, 0x503953, 0x805166, 0xb97772, 0xe7a07d],
                0xffdfa6,
                [0x755c75, 0x4e4c68, 0xb08882],
                [0x2b2e39, 0x694449, 0xd48754],
                [0x3d434f, 0x665c6d, 0xc29686],
            ),
            Winter | Auto => (
                [0x26304a, 0x3e4b69, 0x5d6b8a, 0x8a91aa, 0xb6a7bb],
                0xfbe4cc,
                [0x65748f, 0x48566e, 0xdce7e4],
                [0x1d323f, 0x3a596a, 0x9cb6bf],
                [0x324a60, 0x526b84, 0x95a6b9],
            ),
        };
        Colors {
            sky: sky.map(|color| mix(color, self.surface, 25)),
            sun: mix(sun, self.secondary, 20),
            peaks,
            forest: forest.map(|color| mix(color, self.accent, 20)),
            water,
            glint: mix(sun, self.secondary, 42),
        }
    }
}

struct Raster([[Color; WIDTH as usize]; HEIGHT as usize]);

impl Raster {
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        let left = x.clamp(0, WIDTH) as usize;
        let right = (x + w).clamp(0, WIDTH) as usize;
        for row in &mut self.0[y.clamp(0, HEIGHT) as usize..(y + h).clamp(0, HEIGHT) as usize] {
            row[left..right].fill(color);
        }
    }

    fn pixel(&mut self, x: i32, y: i32, color: Color) {
        self.rect(x, y, 1, 1, color);
    }

    fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), color: Color) {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for step in 0..=steps {
            self.pixel(
                x0 + (x1 - x0) * step / steps,
                y0 + (y1 - y0) * step / steps,
                color,
            );
        }
    }

    fn ridge(&mut self, crest: Crest, body: Color, face: Color, ledge: Color) {
        for edge in crest.windows(2) {
            let [(x0, y0), (x1, y1)] = [edge[0], edge[1]];
            for x in x0..x1 {
                let y = y0 + (y1 - y0) * (x - x0) / (x1 - x0);
                self.rect(x, y, 1, HEIGHT - y, body);
                if y1 > y0 {
                    let depth = 1 + (x - x0) / 3;
                    self.rect(x, y, 1, depth, face);
                    if x < x0 + 3 || (x % 5 > 1 && x < x1 - 2) {
                        self.pixel(x, y, ledge);
                    }
                }
            }
        }
    }

    fn pine(&mut self, x: i32, base: i32, height: i32, dark: Color, light: Color) {
        self.rect(x, base - height + 1, 1, height, dark);
        for i in 0..height - 1 {
            let spread = (i / 2 + i % 2).min(4);
            let y = base - height + i;
            self.rect(x - spread, y, spread * 2 + 1, 1, dark);
            if spread > 0 && i % 3 != 0 {
                self.rect(x - spread, y, spread.min(2), 1, light);
            }
        }
    }
}

const DISTANT: Crest = &[
    (0, 28),
    (18, 22),
    (24, 22),
    (36, 17),
    (41, 17),
    (49, 14),
    (56, 16),
    (62, 15),
    (75, 21),
    (82, 20),
    (96, 24),
    (108, 20),
    (115, 20),
    (130, 17),
    (138, 18),
    (150, 16),
    (156, 16),
    (168, 21),
    (176, 18),
];
const MANSFIELD: Crest = &[
    (0, 30),
    (28, 28),
    (46, 25),
    (53, 22),
    (64, 20),
    (72, 17),
    (80, 17),
    (85, 13),
    (92, 13),
    (98, 15),
    (101, 15),
    (105, 13),
    (109, 13),
    (115, 17),
    (126, 19),
    (134, 23),
    (148, 24),
    (156, 22),
    (165, 23),
    (176, 20),
];
const ADIRONDACKS: Crest = &[
    (0, 27),
    (21, 24),
    (43, 24),
    (56, 21),
    (63, 23),
    (76, 19),
    (82, 18),
    (87, 20),
    (101, 18),
    (110, 14),
    (118, 17),
    (123, 16),
    (132, 20),
    (142, 19),
    (149, 21),
    (162, 20),
    (176, 25),
];
const QUARRY: Crest = &[
    (0, 30),
    (26, 24),
    (34, 25),
    (47, 22),
    (62, 23),
    (75, 21),
    (81, 23),
    (100, 21),
    (112, 20),
    (125, 22),
    (137, 21),
    (149, 24),
    (163, 22),
    (176, 20),
];
const WILLOUGHBY: Crest = &[
    (0, 25),
    (30, 21),
    (52, 14),
    (59, 12),
    (65, 12),
    (75, 14),
    (82, 18),
    (87, 24),
    (94, 29),
    (117, 29),
    (126, 24),
    (131, 15),
    (141, 11),
    (148, 12),
    (156, 12),
    (163, 16),
    (176, 18),
];
const JAY: Crest = &[
    (0, 32),
    (44, 29),
    (56, 24),
    (64, 23),
    (74, 17),
    (84, 15),
    (89, 12),
    (96, 12),
    (100, 14),
    (108, 14),
    (119, 19),
    (125, 18),
    (138, 22),
    (152, 19),
    (161, 19),
    (176, 21),
];

impl Scene {
    fn draw(self) -> Raster {
        let palette = self.colors();
        let mut image = Raster([[0; WIDTH as usize]; HEIGHT as usize]);
        self.sky(&mut image, &palette);
        image.ridge(
            DISTANT,
            palette.peaks[0],
            mix(palette.peaks[0], palette.sky[4], 44),
            mix(palette.peaks[0], palette.sky[4], 85),
        );
        let crest = match self.place {
            Place::Mansfield => MANSFIELD,
            Place::Burlington => ADIRONDACKS,
            Place::Barre => QUARRY,
            Place::Willoughby => WILLOUGHBY,
            Place::Jay => JAY,
        };
        image.ridge(
            crest,
            palette.peaks[1],
            mix(palette.peaks[1], palette.peaks[2], 74),
            palette.peaks[2],
        );
        self.foothills(&mut image, &palette);
        match self.place {
            Place::Mansfield => covered_bridge(&mut image, &palette),
            Place::Burlington => waterfront(&mut image, &palette),
            Place::Barre => granite_quarry(&mut image, &palette),
            Place::Willoughby => lake(&mut image, &palette),
            Place::Jay => tramway(&mut image, &palette),
        }
        for row in &mut image.0 {
            for (x, pixel) in row.iter_mut().take(FADE as usize).enumerate() {
                let ramp = (x * 255 / FADE as usize) as u8;
                let eased = (u32::from(ramp).pow(2) * (765 - 2 * u32::from(ramp)) / 65025) as u8;
                *pixel = mix(self.surface, *pixel, eased);
            }
        }
        image
    }

    fn sky(self, image: &mut Raster, p: &Colors) {
        const DITHER: [[i32; 4]; 4] = [
            [2, 24, 7, 31],
            [36, 12, 39, 17],
            [9, 29, 4, 27],
            [37, 19, 34, 14],
        ];
        let (sun_x, sun_y, radius) = match self.place {
            Place::Mansfield => (119, 10, 8),
            Place::Burlington => (141, 12, 9),
            Place::Barre => (75, 10, 6),
            Place::Willoughby => (110, 13, 7),
            Place::Jay => (134, 8, 7),
        };
        for (y, row) in image.0.iter_mut().enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                let (x, y) = (x as i32, y as i32);
                let dx = x - sun_x;
                let dy = y - sun_y;
                let distance = dx * dx + dy * dy;
                let glow = (y * 7 + (3700 - dx * dx - dy * dy * 4).max(0) / 40).min(159);
                let band = (glow / 40) as usize;
                *pixel =
                    p.sky[band + usize::from(glow % 40 > DITHER[y as usize % 4][x as usize % 4])];
                if distance <= radius * radius {
                    *pixel = if dy > 3 {
                        mix(p.sun, p.sky[4], 92)
                    } else {
                        p.sun
                    };
                }
            }
        }
        for (x, y) in [
            (54, 4),
            (64, 8),
            (88, 5),
            (102, 2),
            (147, 6),
            (157, 3),
            (168, 8),
        ] {
            image.pixel(x, y, mix(p.sun, p.sky[1], 120));
        }
        for (x, y, w) in [
            (43, 12, 15),
            (58, 13, 11),
            (117, 17, 15),
            (144, 11, 19),
            (157, 12, 12),
        ] {
            image.rect(x, y, w, 1, mix(p.sky[2], p.sky[3], 68));
        }
    }

    fn foothills(self, image: &mut Raster, p: &Colors) {
        let crest: Crest = match self.place {
            Place::Willoughby => &[
                (0, 34),
                (38, 28),
                (52, 22),
                (63, 22),
                (78, 25),
                (89, 29),
                (113, 31),
                (125, 28),
                (139, 23),
                (145, 24),
                (156, 22),
                (176, 24),
            ],
            Place::Burlington => &[
                (0, 29),
                (13, 27),
                (24, 28),
                (37, 25),
                (56, 27),
                (76, 26),
                (103, 28),
                (116, 26),
                (138, 26),
                (160, 24),
                (176, 24),
            ],
            _ => &[
                (0, 34),
                (20, 31),
                (32, 30),
                (45, 26),
                (56, 27),
                (65, 26),
                (78, 29),
                (90, 30),
                (107, 26),
                (118, 27),
                (131, 25),
                (144, 27),
                (156, 24),
                (164, 25),
                (176, 24),
            ],
        };
        image.ridge(
            crest,
            p.forest[1],
            mix(p.forest[1], p.forest[2], 88),
            p.forest[2],
        );
        for (index, &(left, top)) in crest.iter().enumerate().skip(2).take(10) {
            for offset in [0, 3, 5] {
                let x = left + offset;
                let base = top + 4 + (x % 3);
                let height = 3 + (x + index as i32) % 3;
                let mid = if self.season == VermontSeason::Autumn && x % 3 != 1 {
                    mix(p.forest[2], 0xa04744, ((x % 5) * 40) as u8)
                } else {
                    p.forest[1]
                };
                image.pine(x, base, height, mid, mix(mid, p.forest[2], 123));
            }
        }
    }
}

fn covered_bridge(image: &mut Raster, p: &Colors) {
    image.ridge(
        &[(0, 39), (70, 38), (101, 34), (176, 30)],
        p.water[0],
        p.water[1],
        p.water[2],
    );
    for (x, y, w) in [
        (92, 38, 12),
        (124, 35, 16),
        (138, 33, 8),
        (154, 37, 12),
        (169, 34, 7),
    ] {
        image.rect(x, y, w, 1, p.water[1]);
    }
    image.rect(106, 32, 3, 4, 0x474448);
    image.rect(140, 30, 3, 4, 0x474448);
    image.rect(103, 27, 42, 6, 0x934847);
    image.rect(103, 28, 42, 1, 0xc37762);
    image.rect(103, 32, 43, 1, 0x552f37);
    for x in (106..139).step_by(4) {
        image.rect(x, 30, 2, 1, p.glint);
    }
    for (y, left, right) in [
        (23, 112, 140),
        (24, 110, 142),
        (25, 108, 144),
        (26, 105, 146),
        (27, 102, 147),
    ] {
        image.rect(
            left,
            y,
            right - left,
            1,
            if y == 23 { 0xc8877b } else { 0x4d3846 },
        );
    }
    image.rect(142, 28, 3, 4, 0x402933);
    image.line((75, 37), (106, 33), mix(p.forest[2], p.glint, 75));
    image.line((145, 33), (169, 29), p.forest[0]);
}

fn waterfront(image: &mut Raster, p: &Colors) {
    for (row, color) in (27..39).zip(
        [p.water[1], p.water[2], p.water[1], p.water[0]]
            .into_iter()
            .chain(std::iter::repeat_n(p.water[0], 8)),
    ) {
        image.rect(0, row, WIDTH, 1, color);
    }
    image.rect(111, 31, 65, 2, p.forest[0]);
    image.rect(105, 33, 71, 1, mix(p.forest[0], p.glint, 83));
    for (x, w, top, wall) in [
        (118, 11, 25, 0x826279),
        (130, 15, 23, 0x945b61),
        (146, 9, 26, 0x54717a),
        (157, 15, 24, 0x755b73),
    ] {
        image.rect(x, top, w, 7, wall);
        image.rect(x - 1, top, w + 2, 1, 0x393746);
        for i in (x + 2..x + w - 1).step_by(3) {
            image.pixel(i, top + 2, p.glint);
            image.pixel(i, top + 4, mix(p.glint, wall, 110));
        }
    }
    image.rect(150, 18, 2, 8, 0x3d3f54);
    image.rect(149, 19, 4, 1, p.glint);
    image.pixel(151, 17, p.sun);
    for (x, y) in [(76, 33), (93, 35)] {
        image.line((x, y - 6), (x, y - 1), p.sun);
        image.line((x, y - 5), (x + 4, y - 1), mix(p.sky[4], p.sun, 145));
        image.rect(x - 2, y, 8, 1, 0x352f49);
        image.rect(x - 4, y + 2, 13, 1, p.water[1]);
    }
}

fn granite_quarry(image: &mut Raster, p: &Colors) {
    let stone = mix(p.peaks[2], 0x85768a, 152);
    for (x, y, w) in [(98, 25, 78), (93, 29, 83), (85, 33, 91), (79, 37, 97)] {
        image.rect(x, y, w, 4, mix(stone, p.peaks[1], (y * 3) as u8));
        image.rect(x, y, w, 1, stone);
        for i in (x + 5..WIDTH).step_by(11) {
            image.line((i, y + 1), (i - 1, y + 3), p.peaks[1]);
        }
    }
    image.rect(95, 36, 45, 3, p.water[0]);
    image.rect(100, 36, 38, 1, p.water[1]);
    image.rect(106, 37, 17, 1, p.water[2]);
    let iron = 0x393448;
    image.rect(133, 13, 2, 14, iron);
    image.rect(128, 12, 35, 1, p.glint);
    image.line((131, 14), (161, 14), iron);
    for x in (135..161).step_by(4) {
        image.line((x, 12), (x + 2, 14), iron);
    }
    image.rect(155, 14, 1, 10, iron);
    image.rect(152, 23, 7, 3, stone);
    image.rect(152, 23, 7, 1, p.peaks[2]);
    image.rect(126, 25, 12, 2, iron);
}

fn lake(image: &mut Raster, p: &Colors) {
    image.ridge(
        &[
            (0, 39),
            (55, 39),
            (83, 33),
            (99, 29),
            (115, 29),
            (126, 33),
            (148, 39),
            (176, 39),
        ],
        p.water[0],
        p.water[1],
        p.water[2],
    );
    for (x, y, w) in [
        (99, 31, 17),
        (108, 32, 12),
        (93, 34, 13),
        (114, 35, 16),
        (103, 36, 10),
        (86, 38, 13),
        (124, 38, 18),
    ] {
        image.rect(x, y, w, 1, p.water[1]);
    }
    for (x, y) in [(104, 33), (117, 36)] {
        image.rect(x, y, 5, 1, p.forest[0]);
        image.pixel(x + 3, y - 1, p.forest[0]);
        image.pixel(x + 2, y, p.glint);
        image.rect(x - 3, y + 1, 9, 1, p.water[2]);
    }
    image.line((68, 31), (93, 30), p.forest[0]);
    image.line((128, 32), (153, 36), p.forest[0]);
}

fn tramway(image: &mut Raster, p: &Colors) {
    image.ridge(
        &[
            (0, 39),
            (64, 38),
            (81, 34),
            (95, 26),
            (106, 26),
            (120, 30),
            (132, 33),
            (176, 34),
        ],
        p.forest[0],
        p.peaks[1],
        p.peaks[2],
    );
    let cable = 0x343448;
    image.rect(87, 12, 2, 19, cable);
    image.rect(82, 13, 11, 1, cable);
    image.rect(154, 23, 2, 13, cable);
    image.rect(150, 24, 9, 1, cable);
    image.line((65, 9), (121, 20), cable);
    image.line((121, 20), (176, 27), cable);
    image.rect(119, 20, 1, 4, cable);
    image.rect(115, 23, 10, 6, 0xa34e50);
    image.rect(116, 24, 8, 2, p.glint);
    image.rect(119, 24, 1, 2, cable);
    image.rect(115, 29, 10, 1, cable);
}

struct Overlay<'a> {
    window: &'a mut Window,
    bounds: Bounds<Pixels>,
    width: u32,
    height: u32,
    scale: f32,
}

impl Overlay<'_> {
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgba) {
        if !(FADE..WIDTH).contains(&x) || y < 0 || y + h > HEIGHT {
            return;
        }
        let at_x = |x: i32| px((x as u32 * self.width).div_ceil(WIDTH as u32) as f32 / self.scale);
        let at_y =
            |y: i32| px((y as u32 * self.height).div_ceil(HEIGHT as u32) as f32 / self.scale);
        let (left, top) = (at_x(x), at_y(y));
        self.window.paint_quad(fill(
            Bounds {
                origin: point(self.bounds.origin.x + left, self.bounds.origin.y + top),
                size: size(at_x((x + w).min(WIDTH)) - left, at_y(y + h) - top),
            },
            color,
        ));
    }
}

impl Scene {
    fn animate(self, pixels: &mut Overlay<'_>, frame: Option<u64>) {
        let p = self.colors();
        let tick = (frame.unwrap_or(0) % 1440) as i32;

        // The ridge stays visible through a slower ribbon of mountain mist.
        let (valley, elevation) = match self.place {
            Place::Mansfield => (76, 22),
            Place::Burlington => (90, 23),
            Place::Barre => (69, 23),
            Place::Willoughby => (96, 24),
            Place::Jay => (99, 20),
        };
        let age = (tick + 32) % 120;
        let mist = rgb(mix(p.peaks[2], p.sky[3], 92));
        let opacity = age.min(119 - age).min(24) as f32 / 116.;
        let edge = valley + age / 10;
        pixels.rect(edge, elevation, 18, 1, mist.alpha(opacity));
        pixels.rect(edge + 6, elevation + 1, 17, 1, mist.alpha(opacity * 0.66));

        // Foreground spruces stay rooted. The tiny top branches bend at
        // different times rather than sliding the whole silhouette.
        let trees: &[(i32, i32, i32)] = match self.place {
            Place::Mansfield => &[
                (57, 39, 7),
                (65, 39, 5),
                (74, 39, 7),
                (162, 37, 7),
                (172, 39, 10),
            ],
            Place::Burlington => &[(53, 39, 7), (61, 39, 5), (171, 39, 9)],
            Place::Barre => &[(53, 39, 7), (64, 39, 6), (75, 39, 8), (172, 39, 6)],
            Place::Willoughby => &[
                (54, 39, 9),
                (63, 39, 7),
                (75, 39, 6),
                (153, 39, 5),
                (167, 39, 10),
                (174, 39, 8),
            ],
            Place::Jay => &[
                (54, 39, 5),
                (63, 39, 7),
                (76, 39, 6),
                (151, 39, 7),
                (166, 39, 9),
            ],
        };
        for &(x, base, height) in trees {
            let sway = ((tick / 6 + x) % 12 >= 8) as i32 - i32::from((tick / 6 + x) % 12 <= 2);
            let dark = rgb(p.forest[0]);
            let light = rgb(mix(p.forest[0], p.forest[2], 108));
            pixels.rect(x, base - height + 1, 1, height - 1, dark);
            for i in 0..height - 1 {
                let center = x + sway * i32::from(i < 3);
                let spread = (i / 2 + i % 2).min(3);
                pixels.rect(center - spread, base - height + i, 2 * spread + 1, 1, dark);
                if spread > 0 && i % 3 != 0 {
                    pixels.rect(center - spread, base - height + i, 1, 1, light);
                }
            }
        }

        // Low cloud and distant mountain light drift in silhouette above the ridges.
        let cloud = rgb(mix(p.sky[3], p.sun, 38));
        for (x, y, w, offset) in [
            (54, 9, 19, 0),
            (80, 7, 15, 39),
            (126, 5, 17, 63),
            (147, 9, 12, 110),
        ] {
            let birth = (tick + offset) % 144;
            let opacity = birth.min(143 - birth).min(24) as f32 / 100.;
            let x = x + birth / 9;
            pixels.rect(x, y, w, 1, cloud.alpha(opacity));
            pixels.rect(x + 4, y - 1, w - 7, 1, cloud.alpha(opacity * 0.65));
        }

        for i in 0..12 {
            let start = (i * 29 + 7) % 117;
            let phase = (tick + i * 37) % 160;
            let envelope = phase.min(159 - phase).min(19) as f32 / 24.;
            let (x, y, color) = match self.season {
                VermontSeason::Winter | VermontSeason::Auto => {
                    (51 + (start + phase / 10) % 118, 4 + phase / 5, 0xd9ebef)
                }
                VermontSeason::Autumn => (
                    51 + (start + phase / 5) % 119,
                    16 + phase / 8,
                    if i % 2 == 0 { 0xf2ba71 } else { 0xe87862 },
                ),
                VermontSeason::Spring => {
                    (51 + (start + phase / 10) % 118, 14 + phase / 8, 0xeebcce)
                }
                VermontSeason::Summer => {
                    (51 + (start + phase / 24) % 118, 27 + (i * 7) % 10, 0xe1e689)
                }
            };
            let width = 1 + i32::from(self.season == VermontSeason::Autumn && phase / 8 % 2 == 0);
            pixels.rect(x, y, width, 1, rgb(color).alpha(envelope));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Place, Scene, VermontSeason};

    #[test]
    fn named_channels_have_distinct_artwork_and_case_insensitive_names() {
        assert_eq!(Place::for_channel("#LoUnGe"), Place::Mansfield);
        assert_eq!(Place::for_channel("#design"), Place::Burlington);
        assert_eq!(Place::for_channel("#rust"), Place::Barre);
        assert_eq!(Place::for_channel("#listening"), Place::Willoughby);
        assert_eq!(Place::for_channel("#hardware"), Place::Jay);
        assert_eq!(Place::for_channel("#MAPLE"), Place::for_channel("#maple"));
    }

    #[test]
    fn every_scene_rasterizes_in_every_season_and_fades_to_the_theme_surface() {
        let mut previous = None;
        for channel in ["#lounge", "#design", "#rust", "#listening", "#hardware"] {
            for season in [
                VermontSeason::Spring,
                VermontSeason::Summer,
                VermontSeason::Autumn,
                VermontSeason::Winter,
            ] {
                let scene = Scene {
                    place: Place::for_channel(channel),
                    season,
                    surface: 0x152427,
                    accent: 0xa3dba5,
                    secondary: 0xf1ae83,
                };
                let raster = scene.draw().0;
                assert!(raster.iter().all(|row| row[0] == scene.surface));
                assert_ne!(Some(raster), previous);
                previous = Some(raster);
            }
        }
    }
}
