//! Original pixel theater: local time and calendar set the decorative mood.
use chrono::{Datelike, Timelike};
use gpui_kit::*;

const W: f32 = 176.;
const H: f32 = 39.;

fn daylight(hour: u32) -> bool {
    (7..19).contains(&hour)
}

fn season(month: u32) -> u32 {
    match month {
        3..=5 => 0,
        6..=8 => 1,
        9..=11 => 2,
        _ => 3,
    }
}

pub(super) fn horizon(
    theme: &crate::theme::Theme,
    compact: bool,
    channel: &str,
    frame: Option<u64>,
) -> impl IntoElement {
    let now = chrono::Local::now();
    let day = daylight(now.hour());
    let season = season(now.month());
    let tick = frame.unwrap_or(0);
    let surface = theme.surface;
    let gold = theme.accent;
    let teal = theme.secondary;
    let seed = channel.bytes().fold(0u32, |a, b| {
        a.wrapping_mul(31)
            .wrapping_add(u32::from(b.to_ascii_lowercase()))
    });
    let (width, height) = if compact { (246., 52.) } else { (352., 78.) };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut rect = |x: f32, y: f32, w: f32, h: f32, color: u32| {
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(
                                bounds.origin.x + bounds.size.width * (x / W),
                                bounds.origin.y + bounds.size.height * (y / H),
                            ),
                            size: size(bounds.size.width * (w / W), bounds.size.height * (h / H)),
                        },
                        rgb(color),
                    ));
                };
                rect(0., 0., W, H, surface);
                rect(30., 0., 146., 39., if day { 0x344e59 } else { 0x101d30 });
                rect(30., 21., 146., 18., if day { 0x607276 } else { 0x263644 });
                for i in 0..22 {
                    let x = 35 + (i * 37 + seed as usize % 19) % 140;
                    let y = 2 + (i * 13 % 17);
                    rect(
                        x as f32,
                        y as f32,
                        1.,
                        1.,
                        if day { 0x9cb4ad } else { 0xb0b8ae },
                    );
                }
                for i in 0..14 {
                    let x = 32 + i * 11;
                    let top = 14 + ((i * 7 + seed as usize % 11) % 12);
                    rect(
                        x as f32,
                        top as f32,
                        10.,
                        (39 - top) as f32,
                        if i % 2 == 0 { 0x1c3039 } else { 0x243940 },
                    );
                    rect(x as f32 + 2., top as f32 - 2., 6., 2., 0x38515a);
                    for row in 0..3 {
                        for col in 0..2 {
                            if !(i + row * 3 + col + (tick / 48) as usize).is_multiple_of(4) {
                                rect(
                                    (x + 2 + col * 4) as f32,
                                    (top + 3 + row * 4) as f32,
                                    1.,
                                    2.,
                                    if day { 0x78908b } else { gold },
                                );
                            }
                        }
                    }
                }
                // A stepped art-deco facade and its illuminated marquee.
                rect(103., 12., 44., 27., 0x172a32);
                rect(108., 9., 34., 3., 0x42615c);
                rect(114., 7., 22., 2., gold);
                for x in [106., 110., 140., 144.] {
                    rect(x, 13., 1., 24., teal);
                }
                rect(105., 20., 40., 12., 0x795a37);
                rect(107., 22., 36., 8., 0x172a32);
                // Tiny original geometric R I T Z lettering.
                for (x, rows) in [
                    (111., [7, 5, 6, 5, 5]),
                    (117., [7, 2, 2, 2, 7]),
                    (123., [7, 2, 2, 2, 2]),
                    (129., [7, 1, 2, 4, 7]),
                ] {
                    for (y, bits) in rows.into_iter().enumerate() {
                        for col in 0..3 {
                            if bits & (4 >> col) != 0 {
                                rect(x + col as f32, 23. + y as f32, 1., 1., gold);
                            }
                        }
                    }
                }
                for i in 0..19 {
                    let color = if (i as u64 + tick / 3).is_multiple_of(4) {
                        0xfff0bb
                    } else {
                        gold
                    };
                    rect(106. + i as f32 * 2., 20., 1., 1., color);
                    rect(106. + i as f32 * 2., 31., 1., 1., color);
                }
                rect(118., 33., 14., 6., 0x0b161e);
                rect(124., 33., 1., 6., gold);
                rect(30., 38., 146., 1., teal);
                // Seasonal, deliberately simulated precipitation/pollen.
                for i in 0..12u64 {
                    let phase = (tick + i * 19) % 96;
                    let x = 48 + ((i * 29 + phase / if season == 2 { 3 } else { 12 }) % 126);
                    let y = (i * 7 + phase / 4) % 37;
                    let color = match season {
                        0 => 0xe7c6be,
                        1 => 0xd5ce83,
                        2 => 0xd99a5e,
                        _ => 0xc8d9da,
                    };
                    rect(
                        x as f32,
                        y as f32,
                        1.,
                        if season == 3 { 2. } else { 1. },
                        color,
                    );
                }
            });
        },
    )
    .w(px(width))
    .h(px(height))
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::{daylight, season};

    #[test]
    fn calendar_and_daylight_boundaries() {
        assert!(!daylight(6));
        assert!(daylight(7));
        assert!(daylight(18));
        assert!(!daylight(19));
        assert_eq!([season(3), season(6), season(9), season(12)], [0, 1, 2, 3]);
    }
}
