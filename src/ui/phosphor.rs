//! iarsee Pixel, composited at device resolution. Cache glyphs, never conversations.
use super::*;
use fontdue::{Font as Face, FontSettings};
use image::{Frame, RgbaImage};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{Arc, LazyLock},
};

static FACE: LazyLock<Face> = LazyLock::new(|| {
    Face::from_bytes(
        include_bytes!("../../assets/iarseePixel.ttf") as &[u8],
        FontSettings::default(),
    )
    .expect("embedded iarsee Pixel")
});

pub(super) fn supported(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && text.bytes().all(|b| (32..=126).contains(&b))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    em: usize,
    color: u32,
    glow: bool,
    texture: bool,
}

struct Sheet {
    key: Key,
    image: Arc<RenderImage>,
    advances: [f32; 95],
    stride: usize,
}

impl Sheet {
    fn new(key: Key) -> Self {
        let em = key.em;
        let stride = em + 6;
        let mut pixels = RgbaImage::new((stride * 16) as u32, (stride * 6) as u32);
        let mut advances = [0.; 95];
        let [_, red, green, blue] = key.color.to_be_bytes();
        for (index, advance) in advances.iter_mut().enumerate() {
            let ch = (index as u8 + 32) as char;
            let (m, mask) = FACE.rasterize(ch, em as f32);
            *advance = m.advance_width;
            if mask.is_empty() {
                continue;
            }
            let coverage = |x: i32, y: i32| -> f32 {
                if x < 0 || y < 0 || x >= m.width as i32 || y >= m.height as i32 {
                    0.
                } else {
                    f32::from(mask[y as usize * m.width + x as usize]) / 255.
                }
            };
            let baseline = (em as f32 * 13. / 16.).round() as i32;
            let top = baseline - m.ymin - m.height as i32;
            for y in -1..=m.height as i32 {
                for x in -1..=m.width as i32 {
                    let v = coverage(x, y);
                    let above = coverage(x, y - 1);
                    let below = coverage(x, y + 1);
                    let left = coverage(x - 1, y);
                    let right = coverage(x + 1, y);
                    // A one-pixel fringe uses the adjacent stroke's energy. The core
                    // stays sharp; a horizontal aperture darkens every other row.
                    let fringe = if key.glow {
                        (above + below + left + right).min(1.8) * 0.095
                    } else {
                        0.
                    };
                    let core = (v * 1.28 - 0.11).clamp(0., 1.);
                    let alpha = core + (1. - core) * fringe;
                    if alpha <= 0. {
                        continue;
                    }
                    let scan = if key.texture && (top + y) % 2 == 0 {
                        0.90
                    } else {
                        1.
                    };
                    let edge = if key.glow {
                        0.14 * (1. - above) * core
                    } else {
                        0.
                    };
                    let tint =
                        |c: u8| ((f32::from(c) + edge * f32::from(255 - c)) * scan).round() as u8;
                    let col = x + m.xmin + 2;
                    let row = y + top + 2;
                    if !(0..stride as i32).contains(&col) || !(0..stride as i32).contains(&row) {
                        continue;
                    }
                    // GPUI RenderImage stores BGRA bytes.
                    pixels.put_pixel(
                        (index % 16 * stride + col as usize) as u32,
                        (index / 16 * stride + row as usize) as u32,
                        image::Rgba([
                            tint(blue),
                            tint(green),
                            tint(red),
                            (alpha * 255.).round() as u8,
                        ]),
                    );
                }
            }
        }
        Self {
            key,
            advances,
            stride,
            image: Arc::new(RenderImage::new([Frame::new(pixels)])),
        }
    }

    fn width(&self, text: &str) -> f32 {
        text.bytes().map(|c| self.advances[(c - 32) as usize]).sum()
    }

    fn paint(&self, text: &str, bounds: Bounds<Pixels>, w: &mut Window) {
        let d = w.scale_factor();
        let start = (f32::from(bounds.origin.x) * d).round();
        let top = (f32::from(bounds.origin.y) * d
            + (f32::from(bounds.size.height) * d - self.key.em as f32) * 0.5)
            .round()
            - 2.;
        let stride = self.stride as f32;
        let mut pen = 0f32;
        for byte in text.bytes() {
            let index = (byte - 32) as usize;
            let left = start + pen.round() - 2.;
            let advance = self.advances[index];
            pen += advance;
            if byte == 32 {
                continue;
            }
            let tile = Bounds {
                origin: point(px(left / d), px(top / d)),
                size: size(px((advance.ceil() + 4.).min(stride) / d), px(stride / d)),
            };
            let atlas = Bounds {
                origin: point(
                    px((left - (index % 16) as f32 * stride) / d),
                    px((top - (index / 16) as f32 * stride) / d),
                ),
                size: size(px(stride * 16. / d), px(stride * 6. / d)),
            };
            let _ = w.paint_image(
                tile,
                atlas,
                Default::default(),
                self.image.clone(),
                0,
                false,
            );
        }
    }
}

#[derive(Default)]
pub(super) struct Ink(RefCell<VecDeque<Arc<Sheet>>>);

impl Ink {
    fn sheet(&self, size: f32, scale: f32, color: u32, a: Appearance) -> Arc<Sheet> {
        let key = Key {
            em: (size * scale).round().clamp(10., 64.) as usize,
            color,
            glow: a.glow,
            texture: a.texture,
        };
        let mut cache = self.0.borrow_mut();
        let sheet = cache
            .iter()
            .position(|s| s.key == key)
            .and_then(|i| cache.remove(i))
            .unwrap_or_else(|| Arc::new(Sheet::new(key)));
        cache.push_front(sheet.clone());
        cache.truncate(32);
        sheet
    }

    pub(super) fn stamp(
        &self,
        text: SharedString,
        color: u32,
        size: f32,
        scale: f32,
        a: Appearance,
    ) -> Div {
        let sheet = self.sheet(size, scale, color, a);
        let width = sheet.width(&text).ceil() / scale;
        let height = sheet.key.em as f32 / scale + 2.;
        div().w(px(width)).h(px(height)).flex_none().child(
            canvas(
                |_, _, _| (),
                move |bounds, (), w, _| sheet.paint(&text, bounds, w),
            )
            .size_full(),
        )
    }
}

impl Iarsee {
    // Keep GPUI's real selection and copy geometry directly underneath the ink.
    // Formatted, wrapped, and non-ASCII text uses the native shaper as a whole.
    pub(super) fn ink_line(
        &self,
        text: &str,
        color: u32,
        size: f32,
        height: f32,
        available: f32,
    ) -> Option<Div> {
        if !self.ws.appearance.pixel_chat
            || !supported(text)
            || size * self.scale > 64.
            || size * self.scale < 10.
        {
            return None;
        }
        let sheet = self.ink.sheet(size, self.scale, color, self.ws.appearance);
        let width = sheet.width(text).ceil() / self.scale;
        if width + 4. > available {
            return None;
        }
        let text = SharedString::from(text.to_owned());
        Some(
            div()
                .relative()
                .w(px(width + 1.))
                .h(px(height))
                .whitespace_nowrap()
                .font_family("iarsee Pixel")
                .font_weight(FontWeight::NORMAL)
                .text_size(px(sheet.key.em as f32 / self.scale))
                .child(
                    Label::new(text.clone())
                        .selectable(true)
                        .line_height(px(height))
                        .text_color(dim(color, 0)),
                )
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), w, _| sheet.paint(&text, bounds, w),
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Appearance, Ink, supported};
    #[test]
    fn readable_at_common_display_scales() {
        let cache = Ink::default();
        for scale in [1., 1.25, 1.5, 2., 3.] {
            let sheet = cache.sheet(13., scale, 0x53ebc2, Appearance::default());
            assert!(sheet.advances.iter().all(|w| *w > 0.));
            assert_eq!(sheet.width("10:08"), sheet.width("23:59"));
            assert!(
                sheet
                    .image
                    .as_bytes(0)
                    .unwrap()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] == 255)
            );
        }
        assert!(!supported("Café 🛰"));
        assert!(!supported("line\nbreak"));
        assert!(supported("0Ol1I [#room]"));
    }
}
