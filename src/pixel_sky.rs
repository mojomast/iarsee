use gpui_kit::*;
use std::sync::OnceLock;

const COLUMNS: usize = 164;
const ROWS: usize = 35;
const FADE: usize = 49;

pub fn horizon(t: &crate::theme::Theme, compact: bool) -> impl gpui_kit::IntoElement {
    static RUNS: OnceLock<Vec<Run>> = OnceLock::new();
    let palette = palette(t);
    let (width, height) = if compact { (246., 52.) } else { (340., 78.) };

    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            let x = grid::<{ COLUMNS + 1 }>(bounds.origin.x, bounds.size.width, scale);
            let y = grid::<{ ROWS + 1 }>(bounds.origin.y, bounds.size.height, scale);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for run in RUNS.get_or_init(build_scene) {
                    let color = palette[run.tone as usize];
                    let background = if run.left < FADE {
                        linear_gradient(
                            90.,
                            linear_color_stop(color.alpha(run.left as f32 / FADE as f32), 0.),
                            linear_color_stop(color.alpha(run.right as f32 / FADE as f32), 1.),
                        )
                    } else {
                        color.into()
                    };
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(x[run.left], y[run.top]),
                            size: size(x[run.right] - x[run.left], y[run.bottom] - y[run.top]),
                        },
                        background,
                    ));
                }
            });
        },
    )
    .w(px(width))
    .h(px(height))
    .flex_shrink_0()
}

fn grid<const N: usize>(origin: Pixels, length: Pixels, scale: f32) -> [Pixels; N] {
    let origin = f32::from(origin) * scale;
    let step = f32::from(length) * scale / (N - 1) as f32;
    std::array::from_fn(|i| px((origin + i as f32 * step).round() / scale))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Night,
    Sky,
    Iris,
    Lavender,
    Rose,
    Apricot,
    Haze,
    Star,
    SunGold,
    SunHoney,
    SunPeach,
    SunCoral,
    SunPink,
    Far,
    FarLit,
    Middle,
    MiddleLit,
    Near,
    NearLit,
    Pine,
    PineLit,
    Roof,
    Wall,
    Window,
    Mast,
    BeaconHalo,
    Beacon,
    BeaconCore,
}

fn palette(t: &crate::theme::Theme) -> [Rgba; Tone::BeaconCore as usize + 1] {
    let surface = rgb(t.surface);
    let violet = rgb(t.secondary);
    let teal = rgb(t.accent);
    let sky = |base| mix(mix(rgb(base), violet, 0.15), surface, 0.19);
    let rock = |base| mix(mix(rgb(base), violet, 0.12), surface, 0.13);
    let forest = |base| mix(mix(rgb(base), teal, 0.13), surface, 0.20);
    [
        mix(rgb(0x171a35), surface, 0.58), // Night
        sky(0x29264a),                     // Sky
        sky(0x484169),                     // Iris
        sky(0x666397),                     // Lavender
        sky(0xa36e9b),                     // Rose
        mix(rgb(0xe6a49b), violet, 0.12),  // Apricot
        sky(0x8379a9),                     // Haze
        mix(rgb(0xf5deea), violet, 0.20),  // Star
        rgb(0xffedbc),                     // SunGold
        rgb(0xffd7a7),                     // SunHoney
        rgb(0xffbc9d),                     // SunPeach
        rgb(0xffa39d),                     // SunCoral
        rgb(0xee8da7),                     // SunPink
        rock(0x4c416a),                    // Far
        rock(0x8e6e9c),                    // FarLit
        rock(0x303e59),                    // Middle
        rock(0x586580),                    // MiddleLit
        forest(0x173744),                  // Near
        forest(0x335864),                  // NearLit
        mix(rgb(0x101f2c), surface, 0.28), // Pine
        forest(0x23434b),                  // PineLit
        rgb(0x1d2033),                     // Roof
        rock(0x55506b),                    // Wall
        rgb(0xffd38d),                     // Window
        rock(0x9993b4),                    // Mast
        rgb(0x99405f),                     // BeaconHalo
        rgb(0xff496d),                     // Beacon
        rgb(0xffe0bf),                     // BeaconCore
    ]
}

fn mix(a: Rgba, b: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: 1.,
    }
}

type Raster = [[Tone; COLUMNS]; ROWS];

struct Run {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    tone: Tone,
}

fn build_scene() -> Vec<Run> {
    use Tone::*;

    let mut image = [[Night; COLUMNS]; ROWS];
    sky(&mut image);
    ridge(
        &mut image,
        &[
            (0, 30),
            (17, 26),
            (25, 27),
            (43, 21),
            (50, 18),
            (54, 20),
            (58, 20),
            (64, 23),
            (70, 22),
            (76, 24),
            (86, 27),
            (95, 27),
            (103, 29),
            (115, 26),
            (127, 22),
            (136, 18),
            (141, 20),
            (146, 20),
            (157, 24),
            (163, 23),
        ],
        Far,
        FarLit,
        &[48..60, 123..139, 144..149],
    );
    ridge(
        &mut image,
        &[
            (0, 32),
            (15, 29),
            (24, 30),
            (36, 26),
            (41, 27),
            (49, 24),
            (52, 25),
            (62, 25),
            (72, 29),
            (79, 28),
            (87, 31),
            (99, 30),
            (106, 31),
            (120, 27),
            (125, 27),
            (132, 25),
            (140, 28),
            (145, 27),
            (154, 23),
            (158, 24),
            (163, 24),
        ],
        Middle,
        MiddleLit,
        &[36..42, 49..59, 119..132, 149..157],
    );
    // Broken rim light on the violet faces, reaching down into the pass.
    for (left, right, y, tone) in [
        (51, 56, 21, FarLit),
        (55, 60, 22, FarLit),
        (59, 62, 23, FarLit),
        (118, 122, 26, FarLit),
        (127, 133, 23, FarLit),
        (132, 136, 21, FarLit),
        (136, 140, 21, MiddleLit),
        (138, 143, 22, MiddleLit),
        (69, 80, 28, MiddleLit),
        (83, 90, 29, Haze),
        (91, 98, 30, MiddleLit),
        (104, 113, 29, MiddleLit),
    ] {
        span(&mut image, left, right, y, tone);
    }
    ridge(
        &mut image,
        &[
            (0, 34),
            (19, 33),
            (30, 31),
            (34, 31),
            (43, 29),
            (47, 30),
            (55, 29),
            (64, 32),
            (77, 33),
            (90, 33),
            (99, 34),
            (114, 33),
            (122, 31),
            (131, 32),
            (141, 29),
            (146, 29),
            (155, 31),
            (163, 29),
        ],
        Near,
        NearLit,
        &[31..43, 53..63, 114..124, 138..148],
    );

    for (x, y) in [(112, 32), (119, 31), (124, 32)] {
        span(&mut image, x - 1, x + 3, y - 1, Roof);
        span(&mut image, x, x + 2, y, Wall);
        image[y][x + 1] = Window;
    }
    for (x, base, height) in [
        (26, 34, 4),
        (33, 34, 6),
        (38, 34, 4),
        (46, 35, 5),
        (53, 35, 4),
        (65, 35, 4),
        (72, 35, 3),
        (133, 35, 4),
        (139, 35, 5),
        (145, 35, 4),
        (151, 35, 7),
        (156, 35, 5),
        (161, 35, 8),
    ] {
        pine(&mut image, x, base, height);
    }

    // Radio relay perched on the right-hand summit.
    let x = 136;
    image[11][x] = BeaconHalo;
    span(&mut image, x - 2, x + 3, 12, BeaconHalo);
    span(&mut image, x - 1, x + 2, 12, Beacon);
    image[12][x] = BeaconCore;
    image[13][x] = Mast;
    span(&mut image, x - 1, x + 2, 14, Mast);
    for y in [15, 16, 17, 18] {
        let leg = usize::from(y >= 17) + 1;
        image[y][x - leg] = Mast;
        image[y][x + leg] = Mast;
    }
    span(&mut image, x - 1, x + 2, 16, Mast);
    span(&mut image, x - 2, x + 3, 18, MiddleLit);

    horizontal_runs(&image)
}

fn sky(image: &mut Raster) {
    use Tone::*;

    const GLOW: [Tone; 6] = [Night, Sky, Iris, Lavender, Rose, Apricot];
    const BAYER: [[f32; 4]; 4] = [
        [0., 8., 2., 10.],
        [12., 4., 14., 6.],
        [3., 11., 1., 9.],
        [15., 7., 13., 5.],
    ];
    for (y, row) in image.iter_mut().enumerate() {
        for (x, tone) in row.iter_mut().enumerate() {
            let dx = (x as f32 - 101.) / 55.;
            let dy = (y as f32 - 19.) / 24.;
            let distance = (dx * dx + dy * dy).sqrt();
            let glow = (5.7 - 5.4 * distance).clamp(0., 5.);
            let band = glow.floor() as usize;
            // Keep flat stretches between the dithered seams. Wider stipples
            // farther from the light make the outer glow read at compact size.
            let seam = ((glow.fract() - 0.25) * 2.).clamp(0., 1.);
            let threshold = (BAYER[y % 4][(x / 2) % 4] + 0.5) / 16.;
            *tone = GLOW[band + usize::from(seam > threshold)];
        }
    }

    for (left, right, y, tone) in [
        (36, 53, 16, Iris),
        (53, 59, 17, Iris),
        (64, 76, 16, Lavender),
        (71, 83, 21, Haze),
        (61, 67, 22, Iris),
        (119, 131, 15, Haze),
        (123, 144, 16, Lavender),
        (146, 157, 17, Iris),
        (127, 141, 20, Haze),
        (45, 56, 14, Sky),
    ] {
        span(image, left, right, y, tone);
    }

    let center: i32 = 101;
    for (y, row) in image.iter_mut().enumerate().take(29).skip(3) {
        let dy = y as i32 - 15;
        let half_width = ((12 * 12 - dy * dy).max(0) as f32).sqrt().floor() as i32;
        let tone = match y {
            3..=7 => SunGold,
            8..=12 => SunHoney,
            13..=16 => SunPeach,
            18..=19 => SunCoral,
            21..=22 => SunCoral,
            24 | 26 => SunPink,
            _ => continue,
        };
        row[(center - half_width) as usize..=(center + half_width) as usize].fill(tone);
    }

    for (x, y, tone) in [
        (39, 8, Haze),
        (45, 5, Star),
        (49, 10, Haze),
        (56, 4, Haze),
        (58, 12, Star),
        (63, 7, Star),
        (66, 5, Haze),
        (71, 9, Haze),
        (74, 4, Star),
        (80, 7, Star),
        (85, 4, Haze),
        (118, 6, Star),
        (126, 3, Haze),
        (130, 8, Star),
        (143, 5, Star),
        (150, 10, Haze),
        (155, 4, Star),
        (158, 12, Haze),
    ] {
        image[y][x] = tone;
    }
    for (x, y) in [(53, 7), (76, 12), (147, 8)] {
        image[y - 1][x] = Haze;
        span(image, x - 1, x + 2, y, Haze);
        image[y][x] = Star;
        image[y + 1][x] = Haze;
    }
}

fn span(image: &mut Raster, left: usize, right: usize, y: usize, tone: Tone) {
    image[y][left..right].fill(tone);
}

fn ridge(
    image: &mut Raster,
    crest: &[(usize, usize)],
    body: Tone,
    rim: Tone,
    lit: &[std::ops::Range<usize>],
) {
    for edge in crest.windows(2) {
        let [(x0, y0), (x1, y1)] = [edge[0], edge[1]];
        for x in x0..=x1 {
            let y = (y0 * (x1 - x) + y1 * (x - x0)) / (x1 - x0);
            for row in &mut image[y..] {
                row[x] = body;
            }
            if lit.iter().any(|range| range.contains(&x)) {
                image[y][x] = rim;
            }
        }
    }
}

fn pine(image: &mut Raster, x: usize, base: usize, height: usize) {
    use Tone::*;

    for dy in 0..height {
        // A narrow top and two staggered tiers rather than a solid triangle.
        let half = [0, 0, 1, 0, 1, 2, 1, 2][dy];
        let y = base - height + dy;
        span(image, x - half, x + half + 1, y, Pine);
        if half > 0 {
            image[y][x - half] = PineLit;
        }
    }
}

fn horizontal_runs(image: &Raster) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut last_by_column = [None::<usize>; COLUMNS];
    for (y, row) in image.iter().enumerate() {
        let mut left = 0;
        while left < COLUMNS {
            let tone = row[left];
            let limit = if left < FADE { FADE } else { COLUMNS };
            let mut right = left + 1;
            while right < limit && row[right] == tone {
                right += 1;
            }
            // Adjacent scanlines with matching spans need only a single quad.
            match last_by_column[left].map(|index| &mut runs[index]) {
                Some(run) if run.bottom == y && run.right == right && run.tone == tone => {
                    run.bottom += 1;
                }
                _ => {
                    last_by_column[left] = Some(runs.len());
                    runs.push(Run {
                        left,
                        right,
                        top: y,
                        bottom: y + 1,
                        tone,
                    });
                }
            }
            left = right;
        }
    }
    runs
}
