//! The Supernintendo Chalmers release reel.
use super::*;
use image::{Frame, imageops::FilterType};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock},
    time::Instant,
};

const WIDTH: f32 = 704.;
const STAGE: f32 = 196.;
const LEAD: f32 = 48.;
const TRACK: f32 = 46.;
const GAP: f32 = 18.;
const SPEED: f32 = 32.;
const INK: u32 = 0x0d1025;
const PAPER: u32 = 0xf6f2ff;
const LILAC: u32 = 0xbac1e6;
const MINT: u32 = 0x83f8d9;
const PINK: u32 = 0xff9dcb;
const GOLD: u32 = 0xffcd8d;
const BORDER: u32 = 0x323956;

static TITLE: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
    let mut pixels = image::load_from_memory(include_bytes!("../../assets/chalmers.png"))
        .expect("embedded Supernintendo Chalmers artwork")
        .resize_exact(1408, 312, FilterType::Nearest)
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(pixels)]))
});

type Track = (&'static str, &'static str);

const CHANGES: &[Track] = &[
    (
        "Channel quiz",
        "A new in-channel quiz app for friendly competition.",
    ),
    (
        "Anonymous traffic monitor",
        "See aggregate channel activity without attaching names to it.",
    ),
    (
        "Richer channel apps",
        "New panel controls, popouts, saved app state and automation grants.",
    ),
    (
        "Windows app isolation",
        "Native process isolation and verification for signed app packages.",
    ),
    (
        "Connection profiles",
        "Save connection details and opt in to Windows Credential Manager for logins.",
    ),
    (
        "Channel management",
        "Manage channels, highlights, ignore rules, aliases and timers.",
    ),
    (
        "Nickname menus",
        "Open common conversation and channel actions right from a nickname.",
    ),
    (
        "Workspace restore",
        "Resume your previous workspace when you open iarsee again.",
    ),
    (
        "IRCv3 improvements",
        "Expanded handling of IRCv3 messages and capabilities.",
    ),
    (
        "0.1.0 preview · Genesis",
        "The first portable Windows preview introduced iarsee and its channel apps.",
    ),
];
const CREDITS: &[Track] = &[
    ("mojomast", "iarsee creator and maintainer."),
    (
        "Rust · GPUI Kit · Tokio",
        "The language, user interface and async runtime behind the client.",
    ),
    (
        "rustls · SQLite · Wasmtime",
        "TLS, local storage and WebAssembly channel apps.",
    ),
    (
        "iarsee Pixel + Display",
        "Original typography, pixel artwork and the grinning yellow e.",
    ),
    (
        "Geist by Vercel",
        "Interface typeface, distributed under the SIL Open Font License.",
    ),
    (
        "The IRC and open-source communities",
        "Thanks to the IRCv3 contributors and the projects that make iarsee possible.",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chapter {
    Changes,
    Credits,
}

impl Chapter {
    const ALL: [Self; 2] = [Self::Changes, Self::Credits];

    fn tracks(self) -> &'static [Track] {
        match self {
            Self::Changes => CHANGES,
            Self::Credits => CREDITS,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Changes => "CHANGELOG",
            Self::Credits => "CREDITS",
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Changes => MINT,
            Self::Credits => PINK,
        }
    }

    fn length(self) -> f32 {
        LEAD + self.tracks().len() as f32 * TRACK + GAP
    }

    fn start(self) -> f32 {
        match self {
            Self::Changes => 0.,
            Self::Credits => Self::Changes.length(),
        }
    }
}

fn reel_length() -> f32 {
    Chapter::Credits.start() + Chapter::Credits.length()
}

#[derive(Default)]
pub(super) struct Reel {
    frozen: Cell<Duration>,
    started: Cell<Option<Instant>>,
    paused: bool,
    cue: f32,
    cued_at: Duration,
    reader: ScrollHandle,
}

impl Reel {
    fn time(&self, running: bool) -> Duration {
        if running {
            let start = self.started.get().unwrap_or_else(|| {
                let now = Instant::now();
                self.started.set(Some(now));
                now
            });
            return self.frozen.get() + start.elapsed();
        }
        if let Some(start) = self.started.take() {
            self.frozen.set(self.frozen.get() + start.elapsed());
        }
        self.frozen.get()
    }

    fn position(&self, elapsed: Duration) -> f32 {
        let since_cue = elapsed.saturating_sub(self.cued_at).as_secs_f32();
        (self.cue + (since_cue - 1.7).max(0.) * SPEED).rem_euclid(reel_length())
    }

    pub(super) fn control(&mut self, command: &str) {
        match command {
            "pause" => {
                self.time(false);
                self.paused = !self.paused;
            }
            "replay" => *self = Self::default(),
            "changelog" | "credits" => {
                let chapter = if command == "credits" {
                    Chapter::Credits
                } else {
                    Chapter::Changes
                };
                self.cued_at = self.time(false);
                self.cue = chapter.start();
                self.reader.set_offset(point(px(0.), px(0.)));
            }
            "up" | "down" => {
                let step = px(3. * TRACK);
                let y = self.reader.offset().y + if command == "up" { step } else { -step };
                let end = self.reader.max_offset().y;
                self.reader.set_offset(point(px(0.), y.clamp(-end, px(0.))));
            }
            _ => {}
        }
    }
}

struct Raster<'a> {
    window: &'a mut Window,
    bounds: Bounds<Pixels>,
    scale: f32,
}

impl Raster<'_> {
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: u32, opacity: f32) {
        let snap = |value: Pixels| px((f32::from(value) * self.scale).round() / self.scale);
        let x = self.bounds.origin.x + px(x);
        let y = self.bounds.origin.y + px(y);
        let origin = point(snap(x), snap(y));
        self.window.paint_quad(fill(
            Bounds {
                origin,
                size: size(
                    snap(x + px(width)) - origin.x,
                    snap(y + px(height)) - origin.y,
                ),
            },
            dim(color, (opacity * 255.) as u8),
        ));
    }

    fn spark(&mut self, x: f32, y: f32, color: u32, opacity: f32) {
        self.rect(x - 4., y, 10., 2., color, opacity * 0.65);
        self.rect(x, y - 4., 2., 10., color, opacity * 0.65);
        self.rect(x, y, 2., 2., PAPER, opacity);
    }
}

fn artwork(time: f32, running: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            if running {
                window.request_animation_frame();
            }
            let _ = window.paint_image(bounds, bounds, Default::default(), TITLE.clone(), 0, false);
            let scale = window.scale_factor();
            let mut crt = Raster {
                window,
                bounds,
                scale,
            };
            for (i, (x, y)) in [
                (17., 16.),
                (39., 43.),
                (65., 9.),
                (285., 15.),
                (303., 57.),
                (339., 45.),
            ]
            .into_iter()
            .enumerate()
            {
                let pulse = (time * 2.8 + i as f32 * 1.9).sin().max(0.).powi(4);
                crt.spark(x * 2., y * 2., LILAC, pulse);
            }
            for (left, top, delay) in [(27., 38., 0.1), (656., 35., 1.4), (601., 114., 2.2)] {
                let age = (time - delay).rem_euclid(6.);
                if age < 0.85 {
                    for i in 0..9 {
                        let travel = age * 66. - i as f32 * 3.;
                        if travel >= 0. {
                            crt.rect(
                                left - travel * 0.35,
                                top + travel * 0.31,
                                3.,
                                2.,
                                if i == 0 { PAPER } else { MINT },
                                (1. - age / 0.85) * (1. - i as f32 / 9.),
                            );
                        }
                    }
                }
            }
        },
    )
    .w(px(WIDTH))
    .h(px(156.))
    .flex_none()
}

fn starfield(time: f32, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut crt = Raster {
                    window,
                    bounds,
                    scale,
                };
                for i in 0..84 {
                    let layer = (i % 3 + 1) as f32;
                    let x = (((i * 157 + 31) % 701) as f32 - time * layer * 9.).rem_euclid(WIDTH);
                    let y = (((i * 63 + 27) % 193) as f32 + time * layer * 3.).rem_euclid(STAGE);
                    let tone = if i % 3 == 1 { PINK } else { MINT };
                    let alpha = if (72. ..WIDTH - 72.).contains(&x) {
                        0.16
                    } else {
                        0.66
                    };
                    crt.rect(x, y, layer, 1., tone, alpha);
                }
                // Two scope traces with hot cores and offset color channels.
                for i in 0..48 {
                    let y = 4. + i as f32 * 4.;
                    let phase = y * 0.055 - time * 3.;
                    let sweep = phase.sin() * 12.;
                    let intensity = 0.19 + 0.58 * phase.cos().abs();
                    crt.rect(29. + sweep, y, 6., 2., color, intensity);
                    crt.rect(25. + sweep, y + 2., 5., 1., 0x8778ff, 0.36);
                    crt.rect(WIDTH - 35. - sweep, y, 6., 2., 0x9a8cff, intensity);
                    crt.rect(WIDTH - 30. - sweep, y + 2., 5., 1., color, 0.31);
                }
                for (y, tint, phase) in [(50., 0x5161b0, 0.), (146., 0xba528d, 2.)] {
                    let top = y + (time * 1.1 + phase).sin() * 39.;
                    for i in 0..7 {
                        let light = (1. - (i as f32 - 3.).abs() / 4.) * 0.20;
                        crt.rect(1., top + i as f32 * 2., WIDTH - 2., 1., tint, light);
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Iarsee {
    pub(super) fn reel_motion(&self, cx: &Context<Self>) -> bool {
        self.ws.appearance.motion && self.ws.theme.motion_ms > 0 && !cx.reduce_motion()
    }

    pub(super) fn animate_about(&self, cx: &Context<Self>) -> bool {
        self.overlay == Some(Overlay::About) && self.reel_motion(cx) && !self.reel.paused
    }

    fn reel_heading(&self, chapter: Chapter) -> Div {
        row()
            .h(px(LEAD))
            .gap_3()
            .items_center()
            .child(
                div()
                    .px_2()
                    .h(px(22.))
                    .line_height(px(21.))
                    .bg(rgb(chapter.color()))
                    .text_color(rgb(INK))
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .child(if chapter == Chapter::Changes {
                        "01"
                    } else {
                        "02"
                    }),
            )
            .child(self.display(chapter.label(), chapter.color(), 21.))
            .child(div().flex_1().h(px(1.)).bg(dim(chapter.color(), 96)))
    }

    fn reel_track(&self, chapter: Chapter, index: usize, (title, details): Track) -> Div {
        row()
            .h(px(TRACK))
            .flex_none()
            .gap_3()
            .border_t_1()
            .border_color(rgb(0x292f50))
            .bg(dim(INK, 218))
            .child(
                div()
                    .w(px(29.))
                    .flex_none()
                    .text_center()
                    .text_size(px(11.))
                    .text_color(rgb(chapter.color()))
                    .child(format!("{:02}", index + 1)),
            )
            .child(
                col()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .line_height(px(19.))
                            .text_color(rgb(PAPER))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(rgb(LILAC))
                            .child(details),
                    ),
            )
    }

    fn moving_reel(&self, position: f32, time: f32) -> Div {
        // Paint only visible rows, including the start of the following loop at the seam.
        let total = reel_length();
        let mut content = div().absolute().inset_0();
        for offset in [0., total] {
            for chapter in Chapter::ALL {
                let start = chapter.start() + offset - position + 5.;
                let entries = chapter
                    .tracks()
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, track)| {
                        (LEAD + index as f32 * TRACK, TRACK, Some((index, track)))
                    });
                for (row_y, height, entry) in std::iter::once((0., LEAD, None)).chain(entries) {
                    let y = start + row_y;
                    if y + height <= 0. || y >= STAGE {
                        continue;
                    }
                    let wave = (time * 1.8 + (row_y + chapter.start()) / 35.).sin() * 4.;
                    let visible = ((y + height) / 27.).min((STAGE - y) / 27.).clamp(0., 1.);
                    let track = match entry {
                        Some((index, item)) => self.reel_track(chapter, index, item),
                        None => self.reel_heading(chapter),
                    };
                    content = content.child(
                        track
                            .absolute()
                            .top(px(y))
                            .left(px(58. + wave))
                            .right(px(58. - wave))
                            .opacity(visible),
                    );
                }
            }
        }
        content
    }

    fn reader(&self, chapter: Chapter) -> impl IntoElement {
        col()
            .id("about-reader")
            .absolute()
            .inset_0()
            .px(px(58.))
            .pt(px(5.))
            .pb_2()
            .overflow_y_scroll()
            .track_scroll(&self.reel.reader)
            .child(self.reel_heading(chapter).flex_none())
            .children(
                chapter
                    .tracks()
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, item)| self.reel_track(chapter, index, item)),
            )
    }

    pub(super) fn about(&self, cx: &Context<Self>) -> Div {
        let motion = self.reel_motion(cx);
        let running = self.animate_about(cx);
        let elapsed = self.reel.time(running);
        let time = if motion { elapsed.as_secs_f32() } else { 0. };
        let position = self.reel.position(elapsed);
        let chapter = if position < Chapter::Credits.start() {
            Chapter::Changes
        } else {
            Chapter::Credits
        };
        let accent = chapter.color();
        let (status, tone) = if running {
            ("LIVE", MINT)
        } else if motion {
            ("PAUSED", GOLD)
        } else {
            ("READ MODE", LILAC)
        };
        let button = |id, label, command, selected: bool| {
            self.tap(id, Choice::Reel(command), cx)
                .h(px(30.))
                .px_3()
                .border_1()
                .border_color(rgb(if selected { accent } else { BORDER }))
                .bg(if selected {
                    dim(accent, 27)
                } else {
                    rgb(0x171b35)
                })
                .text_color(rgb(if selected { accent } else { PAPER }))
                .hover(|s| s.bg(rgb(0x30365a)).border_color(rgb(LILAC)))
                .child(label)
        };

        col()
            .w(px(WIDTH + 2.))
            .border_1()
            .border_color(rgb(0x7978ac))
            .shadow_lg()
            .bg(rgb(INK))
            .font_family("Geist")
            .text_color(rgb(PAPER))
            .text_size(px(13.))
            .child(
                row()
                    .h(px(30.))
                    .px_3()
                    .gap_2()
                    .bg(rgb(0x171b37))
                    .child(dot(tone))
                    .child(tag(status, tone))
                    .child(div().w(px(1.)).h(px(12.)).bg(rgb(BORDER)))
                    .child(tag("IARSEE / RELEASE REEL", PAPER))
                    .child(div().flex_1())
                    .child(tag(
                        #[cfg(target_os = "linux")]
                        "LINUX EDITION",
                        #[cfg(target_os = "macos")]
                        "MACOS EDITION",
                        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                        "WINDOWS EDITION",
                        LILAC,
                    ))
                    .child(self.display(format!("V{}", crate::VERSION), GOLD, 13.)),
            )
            .child(artwork(time, running))
            .child(
                row()
                    .h(px(52.))
                    .px_4()
                    .gap_4()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(0x191936))
                    .child(
                        col()
                            .gap(px(2.))
                            .child(self.display(crate::CODENAME, PAPER, 23.))
                            .child(tag(
                                #[cfg(target_os = "linux")]
                                "An IRC client for Linux. Made for the people behind the nicks.",
                                #[cfg(target_os = "macos")]
                                "An IRC client for macOS. Made for the people behind the nicks.",
                                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                                "An IRC client for Windows. Made for the people behind the nicks.",
                                LILAC,
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        row().gap(px(3.)).children(
                            [0x6d7aea, 0xa28bfb, PINK, GOLD, MINT]
                                .map(|color| div().w(px(13.)).h(px(5.)).bg(rgb(color))),
                        ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(STAGE))
                    .flex_none()
                    .overflow_hidden()
                    .bg(rgb(0x090f26))
                    .child(starfield(time, accent))
                    .child(if motion {
                        self.moving_reel(position, time).into_any_element()
                    } else {
                        self.reader(chapter).into_any_element()
                    }),
            )
            .child(
                row()
                    .h(px(23.))
                    .px_4()
                    .gap_3()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(0x14182f))
                    .child(tag(
                        if chapter == Chapter::Changes {
                            "01 / CHANGELOG"
                        } else {
                            "02 / CREDITS"
                        },
                        accent,
                    ))
                    .child(div().flex_1())
                    .child(if motion {
                        let width = (position / reel_length() * 104.).max(2.);
                        div()
                            .w(px(104.))
                            .h(px(3.))
                            .bg(rgb(BORDER))
                            .child(div().w(px(width)).h_full().bg(rgb(accent)))
                    } else {
                        tag("Scroll to read", LILAC)
                    }),
            )
            .child(
                row()
                    .h(px(48.))
                    .px_4()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(0x161b35))
                    .child(button(
                        "about-changes",
                        "Changelog",
                        "changelog",
                        chapter == Chapter::Changes,
                    ))
                    .child(button(
                        "about-credits",
                        "Credits",
                        "credits",
                        chapter == Chapter::Credits,
                    ))
                    .child(div().flex_1())
                    .children(if motion {
                        [
                            button(
                                "about-pause",
                                if running { "Pause" } else { "Resume" },
                                "pause",
                                false,
                            ),
                            button("about-replay", "Replay", "replay", false),
                        ]
                    } else {
                        [
                            button("about-up", "Page up", "up", false),
                            button("about-down", "Page down", "down", false),
                        ]
                    })
                    .child(
                        self.tap("about-close", Choice::Close, cx)
                            .h(px(30.))
                            .px_4()
                            .bg(rgb(MINT))
                            .text_color(rgb(INK))
                            .font_weight(FontWeight::SEMIBOLD)
                            .hover(|s| s.bg(rgb(PAPER)))
                            .child("Close"),
                    ),
            )
            .child(
                row().children(
                    [0x6d7aea, 0xa28bfb, PINK, GOLD, MINT]
                        .map(|color| div().flex_1().h(px(3.)).bg(rgb(color))),
                ),
            )
    }
}
