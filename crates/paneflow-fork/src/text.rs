pub fn clean_line(raw: &str, max_chars: usize) -> String {
    let mapped: String = raw
        .chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                Some(' ')
            }
            c if c.is_control() || is_invisible(c) => None,
            c => Some(c),
        })
        .collect();
    let capped: String = mapped.trim().chars().take(max_chars).collect();
    capped.trim_end().to_string()
}

pub fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{034F}' | '\u{061C}'
        | '\u{115F}'..='\u{1160}'
        | '\u{17B4}'..='\u{17B5}'
        | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}'
        | '\u{3164}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}'
        | '\u{FFF0}'..='\u{FFFB}'
        | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}'
    )
}

pub fn strip_hidden(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !is_invisible(c) && !c.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_loses_controls_bidi_and_zero_width_characters() {
        assert_eq!(
            clean_line("a\u{202e}b\u{200d}c\u{0}d\u{1b}[1m\u{2066}e\u{feff}", 100),
            "abcd[1me"
        );
    }

    #[test]
    fn line_breaks_and_tabs_become_spaces_and_the_ends_are_trimmed() {
        assert_eq!(
            clean_line("\n one\r\ntwo\tthree\u{2028}four ", 100),
            "one  two three four"
        );
        assert_eq!(clean_line("\u{200b}\u{7}  ", 100), "");
    }

    #[test]
    fn a_line_is_capped_in_characters_without_a_trailing_space() {
        assert_eq!(clean_line("ééééé", 3), "ééé");
        assert_eq!(clean_line("ab cd", 3), "ab");
        assert_eq!(clean_line("  abcdef", 3), "abc");
    }

    const INVISIBLE_RANGES: [(u32, u32); 17] = [
        (0x00AD, 0x00AD),
        (0x034F, 0x034F),
        (0x061C, 0x061C),
        (0x115F, 0x1160),
        (0x17B4, 0x17B5),
        (0x180B, 0x180F),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x206F),
        (0x3164, 0x3164),
        (0xFE00, 0xFE0F),
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFFB),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE0FFF),
    ];

    #[test]
    fn every_default_ignorable_range_is_stripped() {
        for (first, last) in INVISIBLE_RANGES {
            for code in [first, last] {
                let c = char::from_u32(code).unwrap();
                assert_eq!(clean_line(&format!("a{c}b"), 255), "ab", "{code:X}");
                assert_eq!(strip_hidden(&format!("a{c}b")), "ab", "{code:X}");
                assert!(is_invisible(c), "{code:X}");
            }
        }
    }

    #[test]
    fn tag_smuggled_text_comes_out_clean() {
        assert_eq!(
            clean_line("Fix\u{E0049}\u{E0047}\u{E004E} login", 255),
            "Fix login"
        );
    }

    #[test]
    fn visible_text_is_kept() {
        let text = "Café 日本 😀 a-b";
        assert_eq!(clean_line(text, 255), text);
        assert_eq!(strip_hidden(text), text);
    }
}
