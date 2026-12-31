use super::*;

// This is deliberately a small data format, not markup or executable code.
enum Widget<'a> {
    Progress(&'a str, u32, u32),
    Pixel(usize, usize, &'a str),
    Table(Vec<&'a str>, usize, Vec<Vec<&'a str>>),
    Form(&'a str, &'a str, &'a str),
}

fn atom(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.chars().any(char::is_control)
}

fn command(s: &str) -> bool {
    atom(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn parse(line: &str) -> Option<Widget<'_>> {
    if line.len() > 256 || line.chars().any(char::is_control) {
        return None;
    }
    let p: Vec<_> = line.split('|').collect();
    match p.as_slice() {
        ["@progress", label, value, max] if atom(label) => {
            let (value, max) = (value.parse::<u32>().ok()?, max.parse::<u32>().ok()?);
            (max > 0 && max <= 1_000_000 && value <= max)
                .then_some(Widget::Progress(label, value, max))
        }
        ["@pixel", w, h, pixels] => {
            let (w, h) = (w.parse::<usize>().ok()?, h.parse::<usize>().ok()?);
            (w > 0
                && w <= 24
                && h > 0
                && h <= 12
                && w * h <= 192
                && pixels.len() == w * h
                && pixels.bytes().all(|b| (b'0'..=b'5').contains(&b)))
            .then_some(Widget::Pixel(w, h, pixels))
        }
        ["@table", headers, selected, rows] => {
            let headers: Vec<_> = headers.split(',').collect();
            let rows: Vec<Vec<_>> = rows.split(';').map(|r| r.split(',').collect()).collect();
            let selected = selected.parse::<usize>().ok()?;
            if headers.is_empty()
                || headers.len() > 3
                || !headers.iter().all(|s| atom(s))
                || rows.is_empty()
                || rows.len() > 6
                || selected > rows.len()
                || rows.iter().any(|r| {
                    r.len() != headers.len() + 1
                        || !command(r[0])
                        || !r[1..].iter().all(|s| atom(s))
                })
            {
                return None;
            }
            Some(Widget::Table(headers, selected, rows))
        }
        ["@form", label, prefix, button] if atom(label) && command(prefix) && atom(button) => {
            Some(Widget::Form(label, prefix, button))
        }
        _ => None,
    }
}

fn form_value(prefix: &str, value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let value = value.trim();
    (!value.is_empty()).then(|| format!("{prefix} {value}"))
}

impl Iarsee {
    pub(super) fn form_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_field(&self.app_id.clone(), &self.form_input.clone(), window, cx);
    }

    pub(super) fn submit_field(
        &mut self,
        id: &str,
        field: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = self
            .ws
            .plugins
            .entries()
            .into_iter()
            .find(|e| e.id == id && e.enabled)
            .and_then(|e| {
                e.panel.iter().take(8).find_map(|line| match parse(line) {
                    Some(Widget::Form(_, prefix, _)) => Some(prefix.to_owned()),
                    _ => None,
                })
            });
        if let Some(input) = prefix.and_then(|p| form_value(&p, &field.read(cx).value())) {
            field.update(cx, |s, cx| s.set_value("", window, cx));
            self.act(Choice::Widget(id.into(), input), window, cx);
        }
    }

    pub(super) fn widgets(
        &self,
        entry: &crate::plugins::Entry,
        field: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let palette = [t.bg, t.raised, t.muted, t.secondary, t.accent, t.text];
        let mut form_seen = false;
        col()
            .flex_none()
            .gap(px(6.))
            .children(entry.panel.iter().take(8).enumerate().map(|(i, line)| {
                match parse(line) {
                    Some(Widget::Progress(label, value, max)) => {
                        let filled = (u64::from(value) * 20 / u64::from(max)) as usize;
                        col()
                            .gap_1()
                            .child(
                                row()
                                    .justify_between()
                                    .text_size(px(12.))
                                    .child(label.to_owned())
                                    .child(format!("{value} / {max}")),
                            )
                            .child(row().gap(px(1.)).children((0..20).map(|n| {
                                div().flex_1().h(px(8.)).bg(rgb(if n < filled {
                                    t.accent
                                } else {
                                    t.raised
                                }))
                            })))
                    }
                    Some(Widget::Pixel(w, h, pixels)) => {
                        let bytes = pixels.as_bytes();
                        col()
                            .gap(px(0.))
                            .px_2()
                            .bg(rgb(t.bg))
                            .children((0..h).map(|y| {
                                row().gap(px(0.)).children((0..w).map(|x| {
                                    div()
                                        .size(px(6.))
                                        .bg(rgb(palette[(bytes[y * w + x] - b'0') as usize]))
                                }))
                            }))
                    }
                    Some(Widget::Table(headers, selected, rows)) => {
                        let header = row()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .text_size(px(11.))
                            .text_color(rgb(t.muted))
                            .children(
                                headers
                                    .into_iter()
                                    .map(|s| div().flex_1().truncate().child(s.to_owned())),
                            );
                        col()
                            .border_1()
                            .border_color(rgb(t.border))
                            .child(header)
                            .children(rows.into_iter().enumerate().map(|(n, cells)| {
                                let id = entry.id.clone();
                                let input = cells[0].to_owned();
                                row()
                                    .id(("widget-row", i * 8 + n))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.act(
                                            Choice::Widget(id.clone(), input.clone()),
                                            window,
                                            cx,
                                        )
                                    }))
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .border_t_1()
                                    .border_color(rgb(t.border))
                                    .bg(rgb(if selected == n + 1 { t.raised } else { t.bg }))
                                    .text_color(rgb(if selected == n + 1 {
                                        t.accent
                                    } else {
                                        t.text
                                    }))
                                    .children(
                                        cells[1..].iter().map(|s| {
                                            div().flex_1().truncate().child((*s).to_owned())
                                        }),
                                    )
                            }))
                    }
                    Some(Widget::Form(label, prefix, button)) if !form_seen => {
                        form_seen = true;
                        let id = entry.id.clone();
                        let prefix = prefix.to_owned();
                        let field = field.clone();
                        col()
                            .gap_1()
                            .child(div().text_size(px(12.)).child(label.to_owned()))
                            .child(
                                row()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .border_1()
                                            .border_color(rgb(t.border))
                                            .bg(rgb(t.bg))
                                            .child(Input::new(&field).appearance(false)),
                                    )
                                    .child(
                                        row()
                                            .id(("widget-submit", i))
                                            .cursor_pointer()
                                            .px_3()
                                            .py_1()
                                            .bg(rgb(t.accent))
                                            .text_color(rgb(t.bg))
                                            .child(button.to_owned())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(input) =
                                                    form_value(&prefix, &field.read(cx).value())
                                                {
                                                    field.update(cx, |s, cx| {
                                                        s.set_value("", window, cx)
                                                    });
                                                    this.act(
                                                        Choice::Widget(id.clone(), input),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    ),
                            )
                    }
                    _ if !line.is_empty()
                        && line.chars().count() <= 32
                        && line.chars().all(|c| ('▁'..='█').contains(&c)) =>
                    {
                        row()
                            .items_end()
                            .h(px(54.))
                            .gap(px(2.))
                            .children(line.chars().map(|c| {
                                let level = c as u32 - '▁' as u32 + 1;
                                div()
                                    .h(px(6. * level as f32))
                                    .flex_1()
                                    .max_w(px(20.))
                                    .bg(rgb(if level > 5 { t.accent } else { t.secondary }))
                            }))
                    }
                    _ => div()
                        .text_size(px(if i == 0 { 16. } else { 13. }))
                        .text_color(rgb(if i == 0 { t.accent } else { t.text }))
                        .child(line.clone()),
                }
                .flex_none()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{form_value, parse};
    #[test]
    fn rejects_unbounded_or_invalid_widgets() {
        assert!(parse("@pixel|2|2|0125").is_some());
        assert!(parse("@pixel|999|999|0").is_none());
        assert!(parse("@pixel|2|2|0129").is_none());
        assert!(parse("@progress|Load|101|100").is_none());
        assert!(parse("@table|A,B|1|select,One,Two").is_some());
        assert!(parse("@table|A|2|/send,Hi").is_none());
        assert_eq!(form_value("note", " a\nb "), Some("note ab".into()));
    }
}
