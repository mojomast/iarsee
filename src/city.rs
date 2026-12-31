use gpui_kit::*;

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 78.0;
const SHORE: f32 = 55.0;
const SUN_X: f32 = 117.0;
const SUN_Y: f32 = 33.0;

pub fn horizon(theme: &crate::theme::Theme, compact: bool) -> impl gpui_kit::IntoElement {
    let scale = if compact { 2.0 / 3.0 } else { 1.0 };
    let surface = rgb(theme.surface);
    let teal = mix(rgb(0x54ead1), rgb(theme.accent), 0.42);
    let purple = mix(rgb(0xa97be7), rgb(theme.secondary), 0.28);
    let peach = rgb(0xffbe9a);

    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut scene = Scene {
                    window,
                    origin: bounds.origin,
                    scale,
                };
                scene.window.paint_quad(fill(bounds, surface));
                scene.sky(surface, purple, peach);
                scene.skyline(purple, peach, teal);
                scene.water(surface, purple, peach, teal);
                scene.fade_edges(surface);
            });
        },
    )
    .w(px((WIDTH * scale).round()))
    .h(px(HEIGHT * scale))
    .flex_shrink_0()
}

struct Scene<'a> {
    window: &'a mut Window,
    origin: Point<Pixels>,
    scale: f32,
}

impl Scene<'_> {
    fn sky(&mut self, surface: Rgba, purple: Rgba, peach: Rgba) {
        self.rect(
            0.0,
            0.0,
            WIDTH,
            SHORE,
            gradient(
                180.0,
                mix(rgb(0x111027), surface, 0.16),
                mix(rgb(0x632d68), surface, 0.12),
            ),
        );

        // Low violet haze and a striped setting sun between the two tower clusters.
        for halo in (0..8).rev() {
            let spread = halo as f32 * 3.8;
            let points: [(f32, f32); 48] = std::array::from_fn(|index| {
                let angle = std::f32::consts::TAU * index as f32 / 48.0;
                let (sin, cos) = angle.sin_cos();
                (
                    SUN_X + cos * (26.0 + spread),
                    SUN_Y + 5.0 + sin * (22.0 + spread * 0.49),
                )
            });
            self.polygon(&points, mix(purple, peach, 0.56).alpha(0.028));
        }

        for (x, y, opacity) in [
            (31.0, 14.0, 0.44),
            (45.0, 25.0, 0.58),
            (52.0, 8.0, 0.69),
            (77.0, 14.0, 0.52),
            (83.0, 23.0, 0.40),
            (148.0, 17.0, 0.64),
            (159.0, 5.0, 0.47),
            (166.0, 26.0, 0.58),
            (194.0, 10.0, 0.61),
            (211.0, 16.0, 0.45),
            (225.0, 7.0, 0.52),
            (239.0, 24.0, 0.59),
            (252.0, 13.0, 0.47),
        ] {
            self.light(x, y, 1.1, 1.1, peach.alpha(opacity));
        }
        self.rect(204.0, 20.0, 0.85, 4.0, purple.alpha(0.77));
        self.rect(202.6, 21.6, 3.65, 0.85, purple.alpha(0.77));

        self.sun_band(-24.0, 1.5, gradient(180.0, rgb(0xffd4a4), peach));
        for (top, bottom, color) in [
            (3.1, 8.0, 0xffa58f),
            (10.2, 14.1, 0xfa8d9d),
            (16.7, 19.5, 0xe979aa),
            (22.0, 24.0, 0xd76fbc),
        ] {
            self.sun_band(top, bottom, rgb(color));
        }

        for (x, y, width) in [
            (19.0, 39.0, 39.0),
            (146.0, 35.0, 23.0),
            (210.0, 32.0, 47.0),
            (224.0, 39.0, 35.0),
        ] {
            let haze = purple.alpha(0.39);
            self.rect(x, y, width, 0.9, gradient(90.0, haze.alpha(0.0), haze));
        }
    }

    fn sun_band(&mut self, top: f32, bottom: f32, color: impl Into<Background>) {
        const RADIUS: f32 = 24.0;
        const STEPS: usize = 20;
        let start = (top / RADIUS).asin();
        let end = (bottom / RADIUS).asin();
        let mut points = [(0.0, 0.0); 2 * (STEPS + 1)];
        for index in 0..=STEPS {
            let angle = start + (end - start) * index as f32 / STEPS as f32;
            let (sin, cos) = angle.sin_cos();
            let y = SUN_Y + RADIUS * sin;
            points[index] = (SUN_X + RADIUS * cos, y);
            points[2 * STEPS + 1 - index] = (SUN_X - RADIUS * cos, y);
        }
        self.polygon(&points, color);
    }

    fn skyline(&mut self, purple: Rgba, peach: Rgba, teal: Rgba) {
        for (x, roof, width) in [
            (12.0, 49.0, 18.0),
            (25.0, 44.0, 9.0),
            (35.0, 46.0, 16.0),
            (49.0, 38.0, 8.0),
            (72.0, 42.0, 18.0),
            (87.0, 50.0, 8.0),
            (97.0, 48.0, 8.0),
            (116.0, 51.0, 11.0),
            (129.0, 46.0, 8.0),
            (141.0, 49.0, 15.0),
            (161.0, 42.0, 12.0),
            (191.0, 39.0, 11.0),
            (220.0, 42.0, 12.0),
            (230.0, 47.0, 8.0),
            (237.0, 45.0, 14.0),
            (253.0, 50.0, 14.0),
        ] {
            self.rect(x, roof, width, SHORE - roof, rgb(0x302043));
        }

        let ink = rgb(0x141226);
        // Setbacks and antennae give the tall buildings distinct silhouettes.
        for silhouette in [
            &[
                (54.0, SHORE),
                (54.0, 36.0),
                (58.0, 36.0),
                (58.0, 27.0),
                (62.0, 27.0),
                (62.0, 24.0),
                (69.0, 24.0),
                (69.0, 27.0),
                (73.0, 27.0),
                (73.0, SHORE),
            ][..],
            &[
                (169.0, SHORE),
                (169.0, 29.0),
                (173.0, 29.0),
                (173.0, 20.0),
                (178.0, 20.0),
                (178.0, 15.0),
                (184.0, 15.0),
                (184.0, 20.0),
                (189.0, 23.0),
                (189.0, 34.0),
                (194.0, 34.0),
                (194.0, SHORE),
            ],
            &[
                (204.0, SHORE),
                (204.0, 34.0),
                (215.0, 28.0),
                (219.0, 31.0),
                (219.0, 41.0),
                (223.0, 41.0),
                (223.0, SHORE),
            ],
        ] {
            self.polygon(silhouette, ink);
        }

        for (x, top, width, height, color) in [
            (65.0, 17.5, 1.4, 7.0, purple),
            (180.4, 7.5, 1.2, 8.0, peach),
            (214.7, 22.5, 1.2, 6.0, teal),
        ] {
            self.rect(x, top, width, height, color.alpha(0.68));
            self.light(x, top, 1.5, 1.5, color);
        }

        for (x, roof, width, rows, color) in [
            (29.0, 48.0, 13.0, 1, purple),
            (43.0, 44.0, 14.0, 2, teal),
            (61.0, 30.0, 12.0, 5, teal),
            (76.0, 39.0, 12.0, 3, purple),
            (91.0, 47.0, 11.0, 1, peach),
            (104.0, 49.0, 9.0, 1, peach),
            (136.0, 47.0, 12.0, 1, purple),
            (151.0, 39.0, 15.0, 3, peach),
            (174.0, 23.0, 15.0, 7, peach),
            (194.0, 44.0, 10.0, 2, purple),
            (206.0, 35.0, 13.0, 4, teal),
            (225.0, 43.0, 12.0, 2, peach),
            (240.0, 49.0, 12.0, 1, teal),
        ] {
            self.rect(x, roof, width, SHORE - roof, ink);
            let columns = (width / 3.5) as usize;
            for row in 0..rows {
                for column in 0..columns {
                    let pattern = (row * 7 + column * 11 + x as usize) % 9;
                    if pattern < 6 {
                        let opacity = 0.31 + pattern as f32 * 0.10;
                        self.light(
                            x + 1.6 + column as f32 * 3.5,
                            roof + 2.1 + row as f32 * 4.0,
                            1.5,
                            1.5,
                            color.alpha(opacity),
                        );
                    }
                }
            }
        }

        for (x, y, width, color) in [
            (61.0, 29.0, 11.0, teal),
            (77.0, 39.0, 9.0, purple),
            (151.0, 39.0, 13.0, peach),
            (175.0, 21.2, 10.0, peach),
            (178.0, 15.0, 6.0, purple),
            (207.0, 33.8, 11.0, teal),
        ] {
            self.rect(x, y, width, 0.95, color.alpha(0.78));
        }
    }

    fn water(&mut self, surface: Rgba, purple: Rgba, peach: Rgba, teal: Rgba) {
        self.rect(
            0.0,
            SHORE,
            WIDTH,
            HEIGHT - SHORE,
            gradient(180.0, rgb(0x281b3c), mix(rgb(0x0f1529), surface, 0.19)),
        );

        // Converging grid lines break into short, colored reflections near the quay.
        for bottom_x in (0..=280).step_by(20) {
            let bottom_x = bottom_x as f32;
            let top_x = SUN_X + (bottom_x - SUN_X) * 0.34;
            self.line((top_x, SHORE), (bottom_x, HEIGHT), 0.85, purple.alpha(0.24));
        }
        for (y, opacity) in [(58.0, 0.22), (61.5, 0.25), (66.5, 0.26), (73.5, 0.32)] {
            self.rect(0.0, y, WIDTH, 0.85, purple.alpha(opacity));
        }
        self.rect(
            0.0,
            SHORE,
            WIDTH,
            1.15,
            gradient(90.0, purple.alpha(0.38), teal.alpha(0.66)),
        );

        for (x, y, width, color, opacity) in [
            (50.0, 57.5, 20.0, teal, 0.58),
            (62.0, 62.0, 15.0, teal, 0.43),
            (55.0, 67.0, 8.0, teal, 0.32),
            (93.0, 57.5, 34.0, peach, 0.61),
            (103.0, 60.5, 30.0, peach, 0.50),
            (96.0, 64.0, 26.0, peach, 0.38),
            (112.0, 68.0, 26.0, peach, 0.33),
            (103.0, 72.5, 16.0, purple, 0.49),
            (167.0, 57.5, 24.0, purple, 0.76),
            (177.0, 61.5, 13.0, peach, 0.44),
            (180.0, 65.0, 21.0, peach, 0.31),
            (207.0, 57.5, 16.0, teal, 0.74),
            (212.0, 62.0, 23.0, teal, 0.36),
            (222.0, 69.0, 13.0, teal, 0.33),
        ] {
            self.rect(x, y, width, 1.0, color.alpha(opacity));
        }
    }

    fn fade_edges(&mut self, surface: Rgba) {
        let clear = surface.alpha(0.0);
        let feather = 41.0;
        for (x, from, to) in [(0.0, surface, clear), (WIDTH - feather, clear, surface)] {
            self.rect(x, 0.0, feather, HEIGHT, gradient(90.0, from, to));
        }
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: impl Into<Background>) {
        self.window.paint_quad(fill(
            Bounds {
                origin: self.point(x, y),
                size: size(px(width * self.scale), px(height * self.scale)),
            },
            color,
        ));
    }

    fn light(&mut self, x: f32, y: f32, width: f32, height: f32, color: Rgba) {
        let scale = self.scale;
        self.rect(
            (x * scale).round() / scale,
            (y * scale).round() / scale,
            width.max(1.0 / scale),
            height.max(1.0 / scale),
            color,
        );
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Rgba) {
        let mut path = PathBuilder::stroke(px(width * self.scale));
        path.move_to(self.point(from.0, from.1));
        path.line_to(self.point(to.0, to.1));
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn polygon(&mut self, points: &[(f32, f32)], color: impl Into<Background>) {
        let mut path = PathBuilder::fill();
        path.move_to(self.point(points[0].0, points[0].1));
        for &(x, y) in &points[1..] {
            path.line_to(self.point(x, y));
        }
        path.close();
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.scale),
            self.origin.y + px(y * self.scale),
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
