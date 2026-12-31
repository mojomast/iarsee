use gpui_kit::*;

#[path = "landscape/ritz.rs"]
mod ritz;
#[path = "landscape/vermont.rs"]
mod vermont;

pub const ART_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(125);

pub fn artwork_animates(theme: &crate::theme::Theme) -> bool {
    matches!(
        theme.artwork,
        crate::theme::Artwork::Vermont | crate::theme::Artwork::Ritz
    ) && theme.motion_ms > 0
}

/// `frame` is the decorative animation tick, or `None` for a still scene.
pub fn channel_art(
    theme: &crate::theme::Theme,
    compact: bool,
    channel: &str,
    pixel_icons: bool,
    frame: Option<u64>,
) -> AnyElement {
    if theme.artwork == crate::theme::Artwork::Ritz {
        return ritz::horizon(
            theme,
            compact,
            channel,
            frame.filter(|_| artwork_animates(theme)),
        )
        .into_any_element();
    }
    if theme.artwork == crate::theme::Artwork::Vermont {
        return vermont::horizon(
            theme,
            compact,
            channel,
            frame.filter(|_| artwork_animates(theme)),
        )
        .into_any_element();
    }

    match channel {
        "#lounge" if pixel_icons => crate::pixel_sky::horizon(theme, compact).into_any_element(),
        "#lounge" => horizon(theme, compact).into_any_element(),
        "#design" | "#rust" => crate::orbital::horizon(theme, compact).into_any_element(),
        "#listening" | "#hardware" => crate::city::horizon(theme, compact).into_any_element(),
        _ => match channel
            .bytes()
            .fold(0usize, |sum, b| (sum + usize::from(b)) % 3)
        {
            1 => crate::orbital::horizon(theme, compact).into_any_element(),
            2 => crate::city::horizon(theme, compact).into_any_element(),
            _ if pixel_icons => crate::pixel_sky::horizon(theme, compact).into_any_element(),
            _ => horizon(theme, compact).into_any_element(),
        },
    }
}

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 78.0;

pub fn horizon(theme: &crate::theme::Theme, compact: bool) -> impl gpui_kit::IntoElement {
    let scale = if compact { 2. / 3. } else { 1. };
    let surface = rgb(theme.surface);
    let text = rgb(theme.text);
    let violet = mix(rgb(0x999eef), rgb(theme.secondary), 0.65);
    let mint = mix(rgb(0x72e8c6), rgb(theme.accent), 0.65);

    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut scene = Scene {
                    origin: bounds.origin,
                    scale,
                    window,
                };

                scene.window.paint_quad(fill(bounds, surface));
                scene.sky(surface, violet, mint, text);
                scene.mountains(surface, violet, mint);
                scene.tower(mix(mint, text, 0.40));
                scene.fade_edges(surface);
            });
        },
    )
    .w(px((WIDTH * scale).round()))
    .h(px(HEIGHT * scale))
    .flex_shrink_0()
}

fn mix(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: from.r + (to.r - from.r) * amount,
        g: from.g + (to.g - from.g) * amount,
        b: from.b + (to.b - from.b) * amount,
        a: from.a + (to.a - from.a) * amount,
    }
}

struct Scene<'a> {
    origin: Point<Pixels>,
    scale: f32,
    window: &'a mut Window,
}

impl Scene<'_> {
    fn sky(&mut self, surface: Rgba, violet: Rgba, mint: Rgba, text: Rgba) {
        // Thin washes of light behind the moon and along the mountain pass.
        for step in (1..=12).rev() {
            let spread = step as f32 / 12.0;
            let opacity = 0.028 * (1.0 - spread * spread);
            self.ellipse(
                113.0,
                36.0,
                27.0 + 37.0 * spread,
                26.0 + 25.0 * spread,
                violet.alpha(opacity),
            );
            self.ellipse(
                161.0,
                59.0,
                34.0 + 61.0 * spread,
                6.0 + 15.0 * spread,
                mix(violet, mint, 0.55).alpha(opacity * 0.65),
            );
        }

        let starlight = mix(text, violet, 0.32);
        for (x, y, radius, opacity) in [
            (29.0, 24.0, 0.65, 0.58),
            (49.0, 12.0, 0.55, 0.50),
            (69.0, 32.0, 0.65, 0.62),
            (81.0, 10.0, 0.60, 0.62),
            (151.0, 9.0, 0.60, 0.62),
            (158.0, 31.0, 0.55, 0.46),
            (185.0, 24.0, 0.65, 0.64),
            (217.0, 12.0, 0.65, 0.64),
            (241.0, 29.0, 0.55, 0.55),
            (252.0, 11.0, 0.60, 0.49),
        ] {
            self.ellipse(x, y, radius, radius, starlight.alpha(opacity));
        }
        for (x, y, radius) in [(56.0, 22.0, 2.1), (171.0, 16.0, 2.7), (229.0, 24.0, 1.7)] {
            self.polygon(
                &[
                    (x, y - radius),
                    (x + 0.45, y - 0.45),
                    (x + radius * 0.72, y),
                    (x + 0.45, y + 0.45),
                    (x, y + radius),
                    (x - 0.45, y + 0.45),
                    (x - radius * 0.72, y),
                    (x - 0.45, y - 0.45),
                ],
                starlight.alpha(0.84),
            );
        }

        let pearl = mix(violet, text, 0.70);
        let dusk = mix(violet, mint, 0.39);
        self.moon_band(-27.0, 4.4, gradient(180.0, pearl, mix(violet, pearl, 0.27)));
        for (top, bottom, tone) in [
            (5.4, 8.9, 0.12),
            (10.3, 13.6, 0.24),
            (15.3, 18.2, 0.34),
            (20.2, 22.5, 0.46),
            (24.7, 27.0, 0.62),
        ] {
            self.moon_band(top, bottom, mix(dusk, surface, tone));
        }

        let haze = mix(violet, mint, 0.28);
        self.stroke(&[(30.0, 48.0), (67.0, 48.0)], 0.6, haze.alpha(0.32));
        self.stroke(&[(152.0, 45.0), (183.0, 45.0)], 0.6, haze.alpha(0.34));
        self.stroke(&[(208.0, 49.0), (249.0, 49.0)], 0.6, haze.alpha(0.30));
    }

    fn moon_band(&mut self, top: f32, bottom: f32, color: impl Into<Background>) {
        const RADIUS: f32 = 27.0;
        const SIDES: usize = 24;
        let start = (top / RADIUS).asin();
        let sweep = (bottom / RADIUS).asin() - start;
        let mut points = [(0.0, 0.0); (SIDES + 1) * 2];
        for segment in 0..=SIDES {
            let angle = start + sweep * segment as f32 / SIDES as f32;
            let (sin, cos) = angle.sin_cos();
            let half_width = RADIUS * cos;
            let y = 36.0 + RADIUS * sin;
            points[segment] = (113.0 + half_width, y);
            points[2 * SIDES + 1 - segment] = (113.0 - half_width, y);
        }
        self.polygon(&points, color);
    }

    fn mountains(&mut self, surface: Rgba, violet: Rgba, mint: Rgba) {
        // Broad silhouettes establish depth; the facets pick out a few exposed faces.
        self.ridge(
            &[
                (0.0, 57.0),
                (14.0, 53.0),
                (24.0, 54.0),
                (43.0, 45.0),
                (51.0, 47.0),
                (62.0, 40.0),
                (70.0, 44.0),
                (76.0, 43.0),
                (88.0, 49.0),
                (98.0, 47.0),
                (119.0, 55.0),
                (133.0, 50.0),
                (140.0, 52.0),
                (161.0, 42.0),
                (169.0, 46.0),
                (176.0, 45.0),
                (189.0, 51.0),
                (205.0, 53.0),
                (224.0, 44.0),
                (235.0, 48.0),
                (243.0, 46.0),
                (260.0, 51.0),
                (280.0, 53.0),
            ],
            mix(surface, violet, 0.40),
            mix(surface, violet, 0.17),
        );
        self.ridge(
            &[
                (0.0, 65.0),
                (18.0, 62.0),
                (33.0, 56.0),
                (39.0, 57.0),
                (53.0, 49.0),
                (62.0, 53.0),
                (67.0, 52.0),
                (77.0, 59.0),
                (87.0, 58.0),
                (111.0, 64.0),
                (130.0, 58.0),
                (141.0, 60.0),
                (154.0, 52.0),
                (165.0, 54.0),
                (180.0, 51.0),
                (186.0, 52.0),
                (201.0, 44.0),
                (206.0, 46.0),
                (210.0, 46.0),
                (221.0, 52.0),
                (231.0, 54.0),
                (239.0, 53.0),
                (252.0, 58.0),
                (266.0, 60.0),
                (280.0, 57.0),
            ],
            mix(surface, mix(violet, mint, 0.44), 0.50),
            mix(surface, violet, 0.20),
        );
        for facet in [
            &[
                (53.0, 49.0),
                (62.0, 53.0),
                (67.0, 52.0),
                (77.0, 59.0),
                (58.0, 55.0),
                (54.0, 54.0),
            ][..],
            &[
                (154.0, 52.0),
                (165.0, 54.0),
                (180.0, 51.0),
                (171.0, 57.0),
                (161.0, 59.0),
            ],
            &[
                (201.0, 44.0),
                (206.0, 46.0),
                (210.0, 46.0),
                (221.0, 52.0),
                (231.0, 54.0),
                (212.0, 53.0),
                (204.0, 50.0),
            ],
        ] {
            self.polygon(facet, mix(violet, mint, 0.40).alpha(0.25));
        }
        self.ridge(
            &[
                (0.0, 71.0),
                (18.0, 66.0),
                (29.0, 65.0),
                (41.0, 60.0),
                (48.0, 61.0),
                (65.0, 55.0),
                (75.0, 59.0),
                (80.0, 58.0),
                (95.0, 65.0),
                (106.0, 64.0),
                (117.0, 67.0),
                (132.0, 63.0),
                (148.0, 66.0),
                (167.0, 61.0),
                (172.0, 62.0),
                (188.0, 57.0),
                (197.0, 59.0),
                (205.0, 56.0),
                (215.0, 60.0),
                (224.0, 61.0),
                (235.0, 58.0),
                (249.0, 63.0),
                (258.0, 62.0),
                (280.0, 70.0),
            ],
            mix(surface, mint, 0.46),
            mix(surface, mint, 0.17),
        );
        for ledge in [
            &[
                (48.0, 61.0),
                (65.0, 55.0),
                (75.0, 59.0),
                (80.0, 58.0),
                (86.0, 60.8),
            ][..],
            &[
                (176.0, 60.8),
                (188.0, 57.0),
                (197.0, 59.0),
                (205.0, 56.0),
                (215.0, 60.0),
            ],
            &[(227.0, 60.2), (235.0, 58.0), (244.0, 61.2)],
        ] {
            self.stroke(ledge, 0.65, mint.alpha(0.55));
        }
        self.ridge(
            &[
                (0.0, 77.0),
                (22.0, 73.0),
                (36.0, 73.0),
                (56.0, 67.0),
                (68.0, 69.0),
                (76.0, 67.0),
                (93.0, 71.0),
                (110.0, 73.0),
                (127.0, 70.0),
                (139.0, 72.0),
                (154.0, 69.0),
                (160.0, 70.0),
                (173.0, 65.0),
                (186.0, 67.0),
                (195.0, 66.0),
                (211.0, 71.0),
                (226.0, 68.0),
                (238.0, 70.0),
                (250.0, 68.0),
                (280.0, 74.0),
            ],
            mix(surface, mint, 0.25),
            mix(surface, mint, 0.05),
        );
    }

    fn tower(&mut self, light: Rgba) {
        self.stroke(&[(198.3, 45.2), (201.0, 32.5), (203.7, 45.2)], 0.75, light);
        self.stroke(
            &[(199.3, 41.4), (202.1, 38.0), (200.0, 37.2)],
            0.60,
            light.alpha(0.85),
        );
        self.stroke(&[(199.1, 41.4), (202.9, 41.4)], 0.60, light.alpha(0.85));
        self.stroke(&[(201.0, 31.0), (201.0, 35.0)], 0.70, light);
        for (radius, opacity) in [(4.0, 0.80), (7.1, 0.57), (10.4, 0.34)] {
            for side in [-1.0, 1.0] {
                let mut arc = PathBuilder::stroke(px(0.68));
                arc.move_to(self.point(201.0 + side * radius * 0.74, 31.0 - radius * 0.67));
                arc.curve_to(
                    self.point(201.0 + side * radius * 0.74, 31.0 + radius * 0.67),
                    self.point(201.0 + side * radius * 1.30, 31.0),
                );
                self.paint(arc, light.alpha(opacity));
            }
        }
        self.ellipse(201.0, 31.0, 2.1, 2.1, light.alpha(0.16));
        self.ellipse(201.0, 31.0, 0.95, 0.95, light);
    }

    fn fade_edges(&mut self, surface: Rgba) {
        let feather = 46.0;
        let clear = surface.alpha(0.0);
        for (x, from, to) in [(0.0, surface, clear), (WIDTH - feather, clear, surface)] {
            self.window.paint_quad(fill(
                Bounds {
                    origin: self.point(x, 0.0),
                    size: size(px(feather * self.scale), px(HEIGHT * self.scale)),
                },
                gradient(90.0, from, to),
            ));
        }
    }

    fn ridge(&mut self, crest: &[(f32, f32)], top: Rgba, bottom: Rgba) {
        let mut ridge = self.path(PathBuilder::fill(), crest);
        ridge.line_to(self.point(WIDTH, HEIGHT));
        ridge.line_to(self.point(0.0, HEIGHT));
        ridge.close();
        self.paint(ridge, gradient(180.0, top, bottom));
    }

    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Rgba) {
        // Standard cubic approximation of the four quadrants of an ellipse.
        let dx = rx * 0.552_284_8;
        let dy = ry * 0.552_284_8;
        let mut path = PathBuilder::fill();
        path.move_to(self.point(x + rx, y));
        path.cubic_bezier_to(
            self.point(x, y + ry),
            self.point(x + rx, y + dy),
            self.point(x + dx, y + ry),
        );
        path.cubic_bezier_to(
            self.point(x - rx, y),
            self.point(x - dx, y + ry),
            self.point(x - rx, y + dy),
        );
        path.cubic_bezier_to(
            self.point(x, y - ry),
            self.point(x - rx, y - dy),
            self.point(x - dx, y - ry),
        );
        path.cubic_bezier_to(
            self.point(x + rx, y),
            self.point(x + dx, y - ry),
            self.point(x + rx, y - dy),
        );
        path.close();
        self.paint(path, color);
    }

    fn polygon(&mut self, points: &[(f32, f32)], color: impl Into<Background>) {
        let mut path = self.path(PathBuilder::fill(), points);
        path.close();
        self.paint(path, color);
    }

    fn stroke(&mut self, points: &[(f32, f32)], width: f32, color: Rgba) {
        self.paint(self.path(PathBuilder::stroke(px(width)), points), color);
    }

    fn path(&self, mut builder: PathBuilder, points: &[(f32, f32)]) -> PathBuilder {
        let (x, y) = points[0];
        builder.move_to(self.point(x, y));
        for &(x, y) in &points[1..] {
            builder.line_to(self.point(x, y));
        }
        builder
    }

    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.scale),
            self.origin.y + px(y * self.scale),
        )
    }

    fn paint(&mut self, builder: PathBuilder, color: impl Into<Background>) {
        if let Ok(path) = builder.build() {
            self.window.paint_path(path, color);
        }
    }
}

fn gradient(angle: f32, from: Rgba, to: Rgba) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.0),
        linear_color_stop(to, 1.0),
    )
}

#[cfg(test)]
mod artwork_tests {
    use super::artwork_animates;
    use crate::theme::{Artwork, Theme};

    #[test]
    fn ritz_and_vermont_respect_theme_motion() {
        let mut theme = Theme::default();
        for artwork in [Artwork::Ritz, Artwork::Vermont] {
            theme.artwork = artwork;
            theme.motion_ms = 180;
            assert!(artwork_animates(&theme));
            theme.motion_ms = 0;
            assert!(!artwork_animates(&theme));
        }
        theme.artwork = Artwork::Classic;
        theme.motion_ms = 180;
        assert!(!artwork_animates(&theme));
    }
}
