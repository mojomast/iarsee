//! The Genesis title screen. Keep the landscape in one texture; animate only the lights.
use super::*;
use image::{Frame, imageops::FilterType};
use std::sync::{Arc, LazyLock};

const MINT: u32 = 0x7cffe3;
const PAPER: u32 = 0xf1f4ff;
const LILAC: u32 = 0xb7b7fa;
const INK: u32 = 0x080e26;
const WIDTH: f32 = 560.;

static SKY: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
    let original = image::load_from_memory(include_bytes!("../../assets/genesis.png"))
        .expect("embedded Genesis artwork");
    let mut pixels = original
        .resize_exact(1120, 528, FilterType::Nearest)
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(pixels)]))
});

fn panorama(time: Option<f32>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), w, _| {
            let _ = w.paint_image(bounds, bounds, Default::default(), SKY.clone(), 0, false);
            let Some(t) = time else { return };
            let scale = w.scale_factor();
            let snap = |v: f32| px((v * scale).round() / scale);
            let mut light = |x: f32, y: f32, width: f32, color, intensity: f32| {
                let origin = point(
                    snap(f32::from(bounds.origin.x) + x.round() * 2.),
                    snap(f32::from(bounds.origin.y) + y.round() * 2.),
                );
                w.paint_quad(fill(
                    Bounds {
                        origin,
                        size: size(snap(width * 2.), snap(2.)),
                    },
                    dim(color, (intensity * 255.) as u8),
                ));
            };
            for (i, (x, y)) in [
                (28., 23.),
                (73., 18.),
                (188., 28.),
                (238., 9.),
                (209., 68.),
                (61., 57.),
                (253., 59.),
                (115., 11.),
            ]
            .into_iter()
            .enumerate()
            {
                let pulse = (t * 2.4 + i as f32 * 4.).sin().max(0.).powi(4);
                light(x - 2., y, 5., MINT, pulse);
                for offset in [-2., -1., 1., 2.] {
                    light(x, y + offset, 1., PAPER, pulse);
                }
            }
            light(53., 63., 3., 0xfff7ad, (t * 3.).cos().max(0.).powi(6));
            for i in 0..28 {
                let x = 145. + ((i * 37) % 31) as f32 - 15.;
                let y = 100. + ((i * 13) % 30) as f32;
                light(
                    x,
                    y,
                    3.,
                    0xffeaac,
                    0.8 * (i as f32 * 1.7 + t * 3.).sin().max(0.).powi(6),
                );
            }
            // A fresh shower starts when the user replays the scene.
            for (delay, start, slope) in [(0., 113., 0.29), (0.32, 207., 0.23), (0.72, 79., 0.42)] {
                let age = t.rem_euclid(8.) - delay;
                if !(0.0..1.2).contains(&age) {
                    continue;
                }
                for j in 0..21 {
                    let distance = age * 76. - j as f32;
                    if distance >= 0. {
                        light(
                            start - distance,
                            2. + slope * distance,
                            1.,
                            if j < 3 { PAPER } else { MINT },
                            (1. - j as f32 / 21.) * ((1.2 - age) * 3.).min(1.),
                        );
                    }
                }
            }
        },
    )
    .w(px(WIDTH))
    .h(px(264.))
    .flex_none()
}

impl Iarsee {
    pub(super) fn animate_about(&self, cx: &Context<Self>) -> bool {
        self.overlay == Some(Overlay::About)
            && self.ws.appearance.motion
            && self.ws.theme.motion_ms > 0
            && !cx.reduce_motion()
    }

    pub(super) fn about(&self, cx: &Context<Self>) -> Div {
        let time = self
            .animate_about(cx)
            .then(|| self.genesis.elapsed().as_secs_f32());
        let button = |id, text: &'static str, choice| {
            self.tap(id, choice, cx)
                .h(px(29.))
                .px_3()
                .border_1()
                .border_color(rgb(0x384268))
                .text_color(rgb(PAPER))
                .hover(|s| s.bg(rgb(0x29335b)).border_color(rgb(LILAC)))
                .child(text)
        };
        let details = if self.credits {
            col()
                .gap_1()
                .child(self.display("CREDITS", MINT, 13.))
                .child("Rust  /  GPUI Kit  /  Tokio  /  rustls  /  SQLite  /  Wasmtime")
                .child(
                    div()
                        .text_color(rgb(LILAC))
                        .child("iarsee Pixel + Display   /   Geist by Vercel (SIL OFL)"),
                )
        } else {
            col()
                .gap_1()
                .child(
                    row()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(28.))
                                .line_height(px(34.))
                                .text_color(rgb(PAPER))
                                .child(crate::CODENAME),
                        )
                        .child(div().flex_1())
                        .child(if self.ws.appearance.pixel_ui {
                            self.display(crate::VERSION, MINT, 16.)
                        } else {
                            div()
                                .text_size(px(16.))
                                .text_color(rgb(MINT))
                                .child(crate::VERSION)
                        }),
                )
                .child(div().text_color(rgb(LILAC)).child({
                    #[cfg(target_os = "linux")]
                    {
                        "An IRC client for Linux. Made for the people behind the nicks."
                    }
                    #[cfg(target_os = "macos")]
                    {
                        "An IRC client for macOS. Made for the people behind the nicks."
                    }
                    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                    {
                        "An IRC client for Windows. Made for the people behind the nicks."
                    }
                }))
        };
        col()
            .w(px(WIDTH + 2.))
            .border_1()
            .border_color(rgb(0x6c6eb6))
            .shadow_lg()
            .bg(rgb(INK))
            .text_color(rgb(PAPER))
            .text_size(px(13.))
            .child(panorama(time))
            .child(col().h(px(82.)).justify_center().px_4().child(details))
            .child(
                row()
                    .px_4()
                    .h(px(56.))
                    .gap_2()
                    .bg(rgb(0x101831))
                    .border_t_1()
                    .border_color(rgb(0x293159))
                    .child(button(
                        "credits",
                        if self.credits {
                            "About iarsee"
                        } else {
                            "Credits"
                        },
                        Choice::Credits,
                    ))
                    .when(time.is_some(), |r| {
                        r.child(button("replay", "Replay sky", Choice::Replay))
                    })
                    .child(div().flex_1())
                    .child(
                        self.tap("about-close", Choice::Close, cx)
                            .h(px(29.))
                            .px_4()
                            .bg(rgb(MINT))
                            .text_color(rgb(INK))
                            .hover(|s| s.bg(rgb(PAPER)))
                            .child("Close"),
                    ),
            )
            .child(
                row().children(
                    [0x737bef, 0xb59afa, 0xff92b5, 0xffbc88, MINT]
                        .map(|c| div().flex_1().h(px(3.)).bg(rgb(c))),
                ),
            )
    }
}
