#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub mono: bool,
    pub reverse: bool,
}

// The extended IRC palette is ordered in groups of six hue steps.
const PALETTE: [u32; 99] = [
    0xffffff, 0x000000, 0x00007f, 0x009300, 0xff0000, 0x7f0000, 0x9c009c, 0xfc7f00, 0xffff00,
    0x00fc00, 0x009393, 0x00ffff, 0x0000fc, 0xff00ff, 0x7f7f7f, 0xd2d2d2, 0x470000, 0x472100,
    0x474700, 0x324700, 0x004700, 0x00472c, 0x004747, 0x002747, 0x000047, 0x2e0047, 0x470047,
    0x47002a, 0x740000, 0x743a00, 0x747400, 0x517400, 0x007400, 0x007449, 0x007474, 0x004074,
    0x000074, 0x4b0074, 0x740074, 0x740045, 0xb50000, 0xb56300, 0xb5b500, 0x7db500, 0x00b500,
    0x00b571, 0x00b5b5, 0x0063b5, 0x0000b5, 0x7500b5, 0xb500b5, 0xb5006b, 0xff0000, 0xff8c00,
    0xffff00, 0xb2ff00, 0x00ff00, 0x00ffa0, 0x00ffff, 0x008cff, 0x0000ff, 0xa500ff, 0xff00ff,
    0xff0098, 0xff5959, 0xffb459, 0xffff71, 0xcfff60, 0x6fff6f, 0x65ffc9, 0x6dffff, 0x59b4ff,
    0x5959ff, 0xc459ff, 0xff66ff, 0xff59bc, 0xff9c9c, 0xffd39c, 0xffff9c, 0xe2ff9c, 0x9cff9c,
    0x9cffdb, 0x9cffff, 0x9cd3ff, 0x9c9cff, 0xdc9cff, 0xff9cff, 0xff94d3, 0x000000, 0x131313,
    0x282828, 0x363636, 0x4d4d4d, 0x656565, 0x818181, 0x9f9f9f, 0xbcbcbc, 0xe2e2e2, 0xffffff,
];

fn number(chars: &[char], pos: &mut usize, radix: u32, min: usize, max: usize) -> Option<u32> {
    let start = *pos;
    let mut value = 0;
    while *pos < chars.len() && *pos - start < max {
        let Some(digit) = chars[*pos]
            .to_digit(radix)
            .filter(|_| chars[*pos].is_ascii())
        else {
            break;
        };
        value = value * radix + digit;
        *pos += 1;
    }
    if *pos - start < min {
        *pos = start;
        None
    } else {
        Some(value)
    }
}

pub fn parse(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut style = Span::default();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if matches!(
            c,
            '\x02' | '\x03' | '\x04' | '\x0f' | '\x11' | '\x16' | '\x1d' | '\x1e' | '\x1f'
        ) {
            if !style.text.is_empty() {
                spans.push(style.clone());
                style.text.clear();
            }
            match c {
                '\x02' => style.bold = !style.bold,
                '\x1d' => style.italic = !style.italic,
                '\x1f' => style.underline = !style.underline,
                '\x1e' => style.strike = !style.strike,
                '\x11' => style.mono = !style.mono,
                '\x16' => style.reverse = !style.reverse,
                '\x0f' => style = Span::default(),
                '\x03' | '\x04' => {
                    let hex = c == '\x04';
                    let (radix, min, max) = if hex { (16, 6, 6) } else { (10, 1, 2) };
                    let fg = number(&chars, &mut i, radix, min, max);
                    if let Some(fg) = fg {
                        style.fg = if hex {
                            Some(fg)
                        } else {
                            PALETTE.get(fg as usize).copied()
                        };
                        if chars.get(i) == Some(&',') {
                            let mut next = i + 1;
                            if let Some(bg) = number(&chars, &mut next, radix, min, max) {
                                style.bg = if hex {
                                    Some(bg)
                                } else {
                                    PALETTE.get(bg as usize).copied()
                                };
                                i = next;
                            }
                        }
                    } else {
                        style.fg = None;
                        style.bg = None;
                    }
                }
                _ => unreachable!(),
            }
        } else {
            style.text.push(c);
        }
    }
    if !style.text.is_empty() {
        spans.push(style);
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_and_reset() {
        let spans = parse("a\x02bold\x1ditalic\x0fend");
        assert_eq!(
            spans.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            ["a", "bold", "italic", "end"]
        );
        assert!(spans[1].bold && spans[2].bold && spans[2].italic);
        assert!(!spans[3].bold && !spans[3].italic);
    }

    #[test]
    fn colors_and_incomplete_parameters() {
        let spans = parse("\x0304,12red\x03plain \x04aabbcc,123456hex\x04oops");
        assert_eq!((spans[0].fg, spans[0].bg), (Some(0xff0000), Some(0x0000fc)));
        assert_eq!((spans[1].fg, spans[1].bg), (None, None));
        assert_eq!((spans[2].fg, spans[2].bg), (Some(0xaabbcc), Some(0x123456)));
        assert_eq!(spans[3].text, "oops");
        assert_eq!(parse("\x0304,x")[0].text, ",x");
        assert_eq!(parse("\x0399x")[0].fg, None);
    }
}
