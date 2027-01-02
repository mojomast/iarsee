//! A scratch sprite for this window. The preview reads the same in-memory pixels.
use super::*;
use iarsee_workspaces::PixelBoard;
use std::collections::VecDeque;

const SIDE: usize = PixelBoard::SIDE;
// Match the Pixel Board swatches. Entry zero is the erased background.
const COLORS: [u32; PixelBoard::PALETTE_SIZE as usize] = [
    0xf4f1e8, 0x242530, 0x686a78, 0xb8bdc8, 0x883c5c, 0xdf5252, 0xee8a42, 0xf2cc59, 0x2e694e,
    0x57aa58, 0x86c89b, 0x26627a, 0x4b97d5, 0x564ca2, 0xab69c3, 0xe99fbb,
];
const HISTORY: usize = 64;
type Bitmap = [[u8; SIDE]; SIDE];
const BLANK: Bitmap = [[0; SIDE]; SIDE];

#[derive(Clone, Copy)]
enum Edit {
    Move(isize, isize),
    Paint(usize, usize),
    Select(u8),
    Brush,
    Undo,
    Redo,
    Clear,
    Confirm,
    Cancel,
}

struct Drawing {
    pixels: Bitmap,
    cursor: (usize, usize),
    brush: u8,
    erasing: bool,
    confirming: bool,
    undo: VecDeque<Bitmap>,
    redo: Vec<Bitmap>,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            pixels: BLANK,
            cursor: (0, 0),
            brush: 1,
            erasing: false,
            confirming: false,
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }
}

impl Drawing {
    fn ink(&self) -> u8 {
        if self.erasing { 0 } else { self.brush }
    }

    fn replace(&mut self, next: Bitmap) {
        if next == self.pixels {
            return;
        }
        if self.undo.len() == HISTORY {
            self.undo.pop_front();
        }
        self.undo.push_back(self.pixels);
        self.pixels = next;
        self.redo.clear();
    }

    fn apply(&mut self, edit: Edit) {
        let pending = std::mem::take(&mut self.confirming);
        match edit {
            Edit::Move(dx, dy) => {
                let (x, y) = self.cursor;
                self.cursor = (
                    x.saturating_add_signed(dx).min(SIDE - 1),
                    y.saturating_add_signed(dy).min(SIDE - 1),
                );
            }
            Edit::Paint(x, y) if x < SIDE && y < SIDE => {
                self.cursor = (x, y);
                let mut next = self.pixels;
                next[y][x] = self.ink();
                self.replace(next);
            }
            Edit::Select(0) => self.erasing = true,
            Edit::Select(color) if color < PixelBoard::PALETTE_SIZE => {
                self.brush = color;
                self.erasing = false;
            }
            Edit::Brush => self.erasing = false,
            // Undo and redo only move snapshots between the two stacks.
            Edit::Undo => {
                if let Some(previous) = self.undo.pop_back() {
                    self.redo.push(self.pixels);
                    self.pixels = previous;
                }
            }
            Edit::Redo => {
                if let Some(next) = self.redo.pop() {
                    self.undo.push_back(self.pixels);
                    self.pixels = next;
                }
            }
            Edit::Clear => self.confirming = self.pixels != BLANK,
            Edit::Confirm if pending => self.replace(BLANK),
            Edit::Cancel | Edit::Confirm | Edit::Paint(..) | Edit::Select(_) => {}
        }
    }

    fn key(&self, key: &str) -> Option<Edit> {
        Some(match key {
            "left" => Edit::Move(-1, 0),
            "right" => Edit::Move(1, 0),
            "up" => Edit::Move(0, -1),
            "down" => Edit::Move(0, 1),
            "space" | "enter" => Edit::Paint(self.cursor.0, self.cursor.1),
            "z" => Edit::Undo,
            "r" => Edit::Redo,
            "x" => Edit::Clear,
            "y" if self.confirming => Edit::Confirm,
            "n" if self.confirming => Edit::Cancel,
            _ if key.len() == 1 => Edit::Select(u8::from_str_radix(key, 16).ok()?),
            _ => return None,
        })
    }
}

#[derive(Default)]
pub(super) struct Editor {
    drawing: Drawing,
    focus: Option<FocusHandle>,
}

impl Editor {
    pub(super) fn pixels(&self) -> Bitmap {
        self.drawing.pixels
    }
    pub(super) fn load(&mut self, pixels: Bitmap) {
        self.drawing.confirming = false;
        self.drawing.replace(pixels);
    }
}

impl Iarsee {
    pub(super) fn sprite_editor_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = &self.ws.theme;
        let focus = self
            .sprite_editor
            .focus
            .get_or_insert_with(|| cx.focus_handle());
        if self.panel_focus.is_focused(window) {
            self.sprite_editor.drawing.confirming = false;
            window.focus(focus, cx);
        }
        let drawing = &self.sprite_editor.drawing;
        let click = |edit| {
            cx.listener(move |this, _, window, cx| {
                let editor = &mut this.sprite_editor;
                if let Some(focus) = &editor.focus {
                    window.focus(focus, cx);
                }
                editor.drawing.apply(edit);
                cx.notify();
            })
        };
        let accent = t.accent;
        let button = |label: &'static str, edit, selected, enabled| {
            row()
                .id(label)
                .px_2()
                .h(px(28.))
                .rounded(px(2.))
                .border_1()
                .border_color(rgb(if selected { accent } else { t.border }))
                .bg(rgb(t.raised))
                .text_color(rgb(if enabled { t.text } else { t.muted }))
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .hover(move |s| s.border_color(rgb(accent)))
                        .on_click(click(edit))
                })
                .child(label)
        };
        let tools = row()
            .flex_wrap()
            .gap_1()
            .child(button("Brush", Edit::Brush, !drawing.erasing, true))
            .child(button("Erase", Edit::Select(0), drawing.erasing, true))
            .child(button("Undo", Edit::Undo, false, !drawing.undo.is_empty()))
            .child(button("Redo", Edit::Redo, false, !drawing.redo.is_empty()))
            .when(!drawing.confirming, |r| {
                r.child(button(
                    "Clear…",
                    Edit::Clear,
                    false,
                    drawing.pixels != BLANK,
                ))
            })
            .when(drawing.confirming, |r| {
                r.child(button("Cancel (N)", Edit::Cancel, false, true))
                    .child(button("Clear all (Y)", Edit::Confirm, true, true))
            });

        let grid = col()
            .flex_none()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(t.border))
            .children(drawing.pixels.iter().enumerate().map(|(y, pixels)| {
                row()
                    .gap(px(1.))
                    .children(pixels.iter().enumerate().map(|(x, &color)| {
                        div()
                            .id(("sprite-pixel", y * SIDE + x))
                            .flex_none()
                            .size(px(16.))
                            .bg(rgb(COLORS[usize::from(color)]))
                            .cursor_pointer()
                            .hover(move |s| s.border_1().border_color(rgb(accent)))
                            .when(drawing.cursor == (x, y), |cell| {
                                cell.border_1()
                                    .border_color(rgb(0x000000))
                                    .child(div().size_full().border_1().border_color(rgb(0xffffff)))
                            })
                            .on_click(click(Edit::Paint(x, y)))
                    }))
            }));
        let preview = col()
            .flex_none()
            .children(drawing.pixels.iter().map(|pixels| {
                row().children(pixels.iter().map(|&color| {
                    div()
                        .flex_none()
                        .size(px(8.))
                        .bg(rgb(COLORS[usize::from(color)]))
                }))
            }));
        let palette = col()
            .gap_1()
            .children(COLORS.chunks(4).enumerate().map(|(y, colors)| {
                row()
                    .gap_1()
                    .children(colors.iter().enumerate().map(|(x, &color)| {
                        let index = y * 4 + x;
                        let selected = usize::from(drawing.ink()) == index;
                        let label = if matches!(index, 1 | 2 | 4 | 8 | 11 | 13) {
                            0xffffff
                        } else {
                            0x000000
                        };
                        row()
                            .id(("sprite-color", index))
                            .justify_center()
                            .size(px(29.))
                            .border_1()
                            .border_color(rgb(if selected { accent } else { t.border }))
                            .p(px(2.))
                            .when(selected, |s| s.bg(rgb(accent)))
                            .cursor_pointer()
                            .hover(move |s| s.border_color(rgb(accent)))
                            .on_click(click(Edit::Select(index as u8)))
                            .child(
                                row()
                                    .size_full()
                                    .justify_center()
                                    .bg(rgb(color))
                                    .child(tag(format!("{index:X}"), label)),
                            )
                    }))
            }));
        let (x, y) = drawing.cursor;
        col()
            .flex_none()
            .gap_2()
            .track_focus(focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let m = &key.modifiers;
                if m.control || m.platform || m.alt || m.shift {
                    return;
                }
                let drawing = &mut this.sprite_editor.drawing;
                if let Some(edit) = drawing.key(&key.key) {
                    drawing.apply(edit);
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(tools)
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        col()
                            .flex_none()
                            .gap_1()
                            .child(tag(
                                format!("16 × 16   ·   Column {}   Row {}", x + 1, y + 1),
                                t.text,
                            ))
                            .child(grid),
                    )
                    .child(
                        col()
                            .flex_none()
                            .gap_1()
                            .child(tag("Preview · 8×", t.secondary))
                            .child(preview)
                            .child(tag(format!("Palette · {:X}", drawing.ink()), t.text))
                            .child(palette),
                    ),
            )
            .child(self.panel_note(
                "Click a pixel or move with arrows and press Space. 1–F selects a color; 0 erases.",
            ))
            .child(self.panel_note(
                "Z undo · R redo · X clear · Local only, discarded when the window closes.",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{BLANK, Drawing, Edit, HISTORY, PixelBoard, SIDE};

    #[test]
    fn erase_preserves_brush_and_invalid_input_cannot_change_pixels() {
        let mut d = Drawing::default();
        d.apply(Edit::Select(15));
        d.apply(Edit::Paint(15, 0));
        assert_eq!(d.pixels[0][15], 15);
        d.apply(Edit::Select(0));
        d.apply(Edit::Paint(15, 0));
        assert_eq!(d.pixels, BLANK);
        d.apply(Edit::Brush);
        d.apply(Edit::Select(PixelBoard::PALETTE_SIZE));
        d.apply(Edit::Paint(SIDE, 0));
        d.apply(Edit::Paint(0, SIDE));
        assert_eq!(d.ink(), 15);
        assert_eq!(d.cursor, (15, 0));
        assert_eq!(d.undo.len(), 2);
    }

    #[test]
    fn keyboard_cursor_stays_inside_and_paints_the_selected_cell() {
        let mut d = Drawing::default();
        for key in ["up", "left", "right", "down", "a", "space"] {
            d.apply(d.key(key).unwrap());
        }
        assert_eq!(d.pixels[1][1], 10);
        d.apply(Edit::Move(100, 100));
        assert_eq!(d.cursor, (15, 15));
        assert!(d.key("escape").is_none());
        assert!(d.key("y").is_none());
    }

    #[test]
    fn clear_needs_a_fresh_confirmation_and_undo_restores_every_pixel() {
        let mut d = Drawing::default();
        d.apply(Edit::Clear);
        assert!(!d.confirming);
        d.apply(Edit::Paint(0, 0));
        d.apply(Edit::Paint(1, 0));
        let before = d.pixels;
        for edit in [Edit::Cancel, Edit::Move(1, 0), Edit::Select(5)] {
            d.apply(Edit::Clear);
            d.apply(edit);
            d.apply(Edit::Confirm);
            assert_eq!(d.pixels, before);
        }
        d.apply(Edit::Clear);
        d.apply(Edit::Confirm);
        assert_eq!(d.pixels, BLANK);
        d.apply(Edit::Undo);
        assert_eq!(d.pixels, before);
        d.apply(Edit::Redo);
        assert_eq!(d.pixels, BLANK);
    }

    #[test]
    fn history_is_bounded_and_only_new_changes_discard_redo() {
        let mut d = Drawing::default();
        for i in 0..=HISTORY {
            d.apply(Edit::Paint(i % SIDE, i / SIDE));
        }
        assert_eq!(d.undo.len(), HISTORY);
        for _ in 0..=HISTORY {
            d.apply(Edit::Undo);
        }
        assert_eq!(d.pixels[0][0], 1);
        assert_eq!(d.redo.len(), HISTORY);
        d.apply(Edit::Paint(0, 0));
        assert_eq!(d.redo.len(), HISTORY);
        d.apply(Edit::Paint(15, 15));
        assert!(d.redo.is_empty());
        assert_eq!(d.undo.len(), 1);
    }
}
