pub fn clean_line(raw: &str, max_chars: usize) -> String {
    let mapped: String = raw
        .chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                Some(' ')
            }
            c if c.is_control() || is_bidi_or_zero_width(c) => None,
            c => Some(c),
        })
        .collect();
    let capped: String = mapped.trim().chars().take(max_chars).collect();
    capped.trim_end().to_string()
}

fn is_bidi_or_zero_width(c: char) -> bool {
    matches!(c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
        | '\u{200E}' | '\u{200F}' | '\u{061C}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2066}'..='\u{2069}'
        | '\u{206A}'..='\u{206F}'
        | '\u{FFF9}'..='\u{FFFB}'
    )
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
}
