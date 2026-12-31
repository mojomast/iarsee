use gpui_kit::*;
use std::f32::consts::{PI, TAU};

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 78.0;
const PLANET: (f32, f32) = (141.0, 39.0);
const RADIUS: f32 = 25.0;
const TILT: f32 = -0.26;

pub fn horizon(theme: &crate::theme::Theme, compact: bool) -> impl gpui_kit::IntoElement {
    let scale = if compact { 2. / 3. } else { 1. };
    let surface = rgb(theme.surface);
    let violet = mix(rgb(0x9da7f4), rgb(theme.secondary), 0.38);
    let teal = mix(rgb(0x64d9cd), rgb(theme.accent), 0.34);
    let pearl = mix(violet, rgb(theme.text), 0.66);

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
                scene.starfield(violet, teal, pearl);
                scene.rings(PI, TAU, violet, teal, 0.55);
                scene.planet(surface, violet, teal, pearl);
                scene.rings(0.0, PI, violet, teal, 1.0);
                scene.satellites(surface, violet, teal, pearl);
                scene.fade_edges(surface);
            });
        },
    )
    .w(px((WIDTH * scale).round()))
    .h(px(HEIGHT * scale))
    .flex_shrink_0()
}

struct Scene<'a> {
    origin: Point<Pixels>,
    scale: f32,
    window: &'a mut Window,
}

impl Scene<'_> {
    fn starfield(&mut self, violet: Rgba, teal: Rgba, pearl: Rgba) {
        for step in (0..9).rev() {
            let spread = step as f32 / 8.0;
            self.disc(
                (139.0, 39.0),
                (38.0 + spread * 67.0, 22.0 + spread * 17.0),
                -0.12,
                mix(violet, teal, spread).alpha(0.035 - 0.018 * spread),
            );
        }

        let orbit = Ellipse::new((139.0, 39.0), (121.0, 24.0), -0.14);
        self.arc(orbit, 3.04, 4.79, 0.85, violet.alpha(0.29));
        self.arc(orbit, 5.02, 6.35, 0.85, violet.alpha(0.27));
        self.arc(orbit, 0.16, 2.77, 0.9, teal.alpha(0.33));
        let outer = Ellipse::new((139.0, 39.0), (145.0, 30.0), -0.14);
        self.arc(outer, 3.23, 4.45, 0.75, teal.alpha(0.20));
        self.arc(outer, 0.16, 1.49, 0.75, violet.alpha(0.23));

        for (x, y, radius, opacity) in [
            (26.0, 40.0, 0.75, 0.60),
            (39.0, 19.0, 0.85, 0.66),
            (48.0, 57.0, 0.65, 0.58),
            (59.0, 17.0, 0.68, 0.52),
            (68.0, 39.0, 0.84, 0.52),
            (76.0, 13.0, 0.71, 0.70),
            (79.0, 57.0, 0.68, 0.61),
            (93.0, 29.0, 0.69, 0.48),
            (105.0, 10.0, 0.85, 0.54),
            (107.0, 68.0, 0.68, 0.68),
            (165.0, 67.0, 0.74, 0.62),
            (170.0, 8.0, 0.67, 0.58),
            (187.0, 42.0, 0.78, 0.63),
            (192.0, 11.0, 0.72, 0.73),
            (205.0, 59.0, 0.67, 0.57),
            (217.0, 10.0, 0.78, 0.55),
            (226.0, 64.0, 0.67, 0.47),
            (231.0, 34.0, 0.72, 0.55),
            (246.0, 12.0, 0.87, 0.60),
            (253.0, 46.0, 0.79, 0.59),
        ] {
            self.disc((x, y), (radius, radius), 0.0, pearl.alpha(opacity));
        }

        for (x, y, radius, color) in [
            (55.0, 31.0, 2.6, teal),
            (91.0, 64.0, 1.9, violet),
            (182.0, 21.0, 2.5, violet),
            (224.0, 22.0, 2.0, teal),
            (238.0, 49.0, 2.9, violet),
        ] {
            let glow = mix(color, pearl, 0.45);
            self.polygon(
                &[
                    (x, y - radius),
                    (x + 0.42, y - 0.42),
                    (x + radius * 0.75, y),
                    (x + 0.42, y + 0.42),
                    (x, y + radius),
                    (x - 0.42, y + 0.42),
                    (x - radius * 0.75, y),
                    (x - 0.42, y - 0.42),
                ],
                glow.alpha(0.86),
            );
        }
    }

    fn rings(&mut self, start: f32, end: f32, violet: Rgba, teal: Rgba, strength: f32) {
        for (rx, ry, width, color, opacity) in [
            (47.0, 7.3, 1.15, violet, 0.65),
            (55.0, 9.4, 2.2, violet, 0.57),
            (61.0, 11.9, 1.3, teal, 0.85),
            (67.0, 14.9, 0.9, violet, 0.59),
            (73.0, 17.6, 0.82, teal, 0.25),
        ] {
            self.arc(
                Ellipse::new(PLANET, (rx, ry), TILT),
                start,
                end,
                width,
                color.alpha(opacity * strength),
            );
        }
    }

    fn planet(&mut self, surface: Rgba, violet: Rgba, teal: Rgba, pearl: Rgba) {
        let shadow = mix(surface, mix(violet, teal, 0.35), 0.23);
        self.disc(
            PLANET,
            (RADIUS, RADIUS),
            0.0,
            gradient(144.0, mix(surface, violet, 0.75), shadow),
        );

        // Latitude curves bow toward the viewer and meet the limb at their ends.
        let plane = Ellipse::new(PLANET, (RADIUS, RADIUS), TILT);
        for (top, bottom, color, opacity) in [
            (-1.09, -0.96, pearl, 0.38),
            (-0.82, -0.65, teal, 0.42),
            (-0.58, -0.43, shadow, 0.66),
            (-0.38, -0.24, pearl, 0.63),
            (-0.18, -0.06, violet, 0.46),
            (0.05, 0.20, teal, 0.48),
            (0.28, 0.40, shadow, 0.68),
            (0.46, 0.56, violet, 0.48),
            (0.68, 0.82, teal, 0.40),
        ] {
            let latitude = |angle: f32, step: usize| {
                let (sin, cos) = angle.sin_cos();
                let across = step as f32 / 16.0 - 1.0;
                plane.transform(
                    cos * across,
                    sin + 0.16 * cos * cos * (1.0 - across * across),
                )
            };
            let points: [(f32, f32); 66] = std::array::from_fn(|step| {
                if step <= 32 {
                    latitude(top, step)
                } else {
                    latitude(bottom, 65 - step)
                }
            });
            self.polygon(
                &points,
                gradient(105.0, color.alpha(opacity), color.alpha(opacity * 0.23)),
            );
        }

        let limb = Ellipse::new(PLANET, (RADIUS - 0.6, RADIUS - 0.6), 0.0);
        self.arc(limb, 3.26, 5.59, 0.95, pearl.alpha(0.73));
        self.arc(limb, 1.52, 2.78, 0.82, teal.alpha(0.38));
        self.disc((151.0, 31.6), (3.9, 1.25), TILT, violet.alpha(0.62));
        self.disc((150.4, 31.5), (2.3, 0.60), TILT, pearl.alpha(0.55));
    }

    fn satellites(&mut self, surface: Rgba, violet: Rgba, teal: Rgba, pearl: Rgba) {
        for (center, radius, color) in [
            ((82.0, 24.0), 5.0, violet),
            ((213.0, 42.0), 3.8, teal),
            ((70.0, 63.0), 2.1, teal),
        ] {
            self.disc(
                center,
                (radius, radius),
                0.0,
                gradient(145.0, color, mix(surface, color, 0.25)),
            );
            self.arc(
                Ellipse::new(center, (radius - 0.4, radius - 0.4), 0.0),
                PI,
                4.9,
                0.85,
                pearl.alpha(0.77),
            );
        }

        for (x, y, size, color) in [
            (55.0, 47.0, 2.0, violet),
            (60.0, 49.0, 1.24, teal),
            (65.0, 47.0, 0.85, violet),
            (196.0, 55.0, 2.1, violet),
            (201.0, 52.0, 1.35, teal),
            (205.0, 50.5, 0.88, violet),
        ] {
            let tip = (x - size, y + size * 0.20);
            let face = (x - size * 0.15, y - size * 0.85);
            let edge = (x + size, y - size * 0.15);
            let corner = (x + size * 0.15, y + size * 0.68);
            self.polygon(&[tip, face, edge, corner], color.alpha(0.50));
            self.polygon(&[tip, face, edge], color.alpha(0.70));
        }
    }

    fn fade_edges(&mut self, surface: Rgba) {
        let feather = 46.0;
        let clear = surface.alpha(0.0);
        for (x, from, to) in [(0.0, surface, clear), (WIDTH - feather, clear, surface)] {
            self.window.paint_quad(fill(
                Bounds {
                    origin: self.point((x, 0.0)),
                    size: size(px(feather * self.scale), px(HEIGHT * self.scale)),
                },
                gradient(90.0, from, to),
            ));
        }
    }

    fn disc(
        &mut self,
        center: (f32, f32),
        radii: (f32, f32),
        tilt: f32,
        color: impl Into<Background>,
    ) {
        let ellipse = Ellipse::new(center, radii, tilt);
        let points: [(f32, f32); 64] =
            std::array::from_fn(|step| ellipse.at(TAU * step as f32 / 64.0));
        self.polygon(&points, color);
    }

    fn arc(&mut self, ellipse: Ellipse, start: f32, end: f32, width: f32, color: Rgba) {
        let points: [(f32, f32); 49] =
            std::array::from_fn(|step| ellipse.at(start + (end - start) * step as f32 / 48.0));
        self.paint(
            self.path(PathBuilder::stroke(px(width * self.scale)), &points),
            color,
        );
    }

    fn polygon(&mut self, points: &[(f32, f32)], color: impl Into<Background>) {
        let mut path = self.path(PathBuilder::fill(), points);
        path.close();
        self.paint(path, color);
    }

    fn path(&self, mut path: PathBuilder, points: &[(f32, f32)]) -> PathBuilder {
        path.move_to(self.point(points[0]));
        for &point in &points[1..] {
            path.line_to(self.point(point));
        }
        path
    }

    fn paint(&mut self, path: PathBuilder, color: impl Into<Background>) {
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn point(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.scale),
            self.origin.y + px(y * self.scale),
        )
    }
}

#[derive(Clone, Copy)]
struct Ellipse {
    center: (f32, f32),
    radii: (f32, f32),
    sin: f32,
    cos: f32,
}

impl Ellipse {
    fn new(center: (f32, f32), radii: (f32, f32), tilt: f32) -> Self {
        let (sin, cos) = tilt.sin_cos();
        Self {
            center,
            radii,
            sin,
            cos,
        }
    }

    fn at(&self, angle: f32) -> (f32, f32) {
        let (sin, cos) = angle.sin_cos();
        self.transform(cos, sin)
    }

    fn transform(&self, x: f32, y: f32) -> (f32, f32) {
        let x = self.radii.0 * x;
        let y = self.radii.1 * y;
        (
            self.center.0 + self.cos * x - self.sin * y,
            self.center.1 + self.sin * x + self.cos * y,
        )
    }
}

fn mix(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: from.r + (to.r - from.r) * amount,
        g: from.g + (to.g - from.g) * amount,
        b: from.b + (to.b - from.b) * amount,
        a: from.a + (to.a - from.a) * amount,
    }
}

fn gradient(angle: f32, from: Rgba, to: Rgba) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.0),
        linear_color_stop(to, 1.0),
    )
}
