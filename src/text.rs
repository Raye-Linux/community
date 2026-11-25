//! What people type is kept as plain text and always shown as text: the
//! pages never build HTML from it. This only bounds and tidies it.

pub const MESSAGE_MAX: usize = 2000;
pub const NAME_MAX: usize = 64;
pub const REASON_MAX: usize = 500;

/// Removes control characters (keeps new lines and tabs), the invisible
/// direction overrides that make text read backwards, trims, and caps the
/// number of blank lines in a row.
pub fn clean(raw: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut blank_run = 0;
    for c in raw.chars() {
        let bidi = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
        if c == '\n' && keep_newlines {
            blank_run += 1;
            if blank_run <= 3 {
                out.push('\n');
            }
            continue;
        }
        if c == '\r' || bidi || (c.is_control() && !(c == '\t' && keep_newlines)) {
            if c == '\n' {
                out.push(' ');
            }
            continue;
        }
        if !c.is_whitespace() {
            blank_run = 0;
        }
        out.push(c);
    }
    out.trim().to_owned()
}

/// A message: 1 to 2000 characters once cleaned.
pub fn message(raw: &str) -> Option<String> {
    let s = clean(raw, true);
    (!s.is_empty() && s.chars().count() <= MESSAGE_MAX).then_some(s)
}

/// A display name from the account: never empty, never long, one line.
pub fn name(raw: &str) -> String {
    let s: String = clean(raw, false).chars().take(NAME_MAX).collect();
    if s.is_empty() {
        "Raye user".into()
    } else {
        s
    }
}

pub fn reason(raw: &str) -> Option<String> {
    let s = clean(raw, true);
    (s.chars().count() <= REASON_MAX).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_kept_as_text_not_removed_or_rendered() {
        assert_eq!(message("<script>alert(1)</script>").unwrap(), "<script>alert(1)</script>");
    }

    #[test]
    fn empty_and_too_long_messages_are_refused() {
        assert!(message("   \n\t ").is_none());
        assert!(message(&"a".repeat(MESSAGE_MAX + 1)).is_none());
        assert!(message(&"é".repeat(MESSAGE_MAX)).is_some(), "characters, not bytes");
    }

    #[test]
    fn controls_and_direction_overrides_are_dropped() {
        assert_eq!(message("a\u{0}b\u{202E}c\u{7}d").unwrap(), "abcd");
        assert_eq!(message("one\r\ntwo").unwrap(), "one\ntwo");
        assert_eq!(message("a\n\n\n\n\n\nb").unwrap(), "a\n\n\nb");
    }

    #[test]
    fn names_are_one_line_and_bounded() {
        assert_eq!(name("Ana\nTremblay"), "Ana Tremblay");
        assert_eq!(name(&"x".repeat(200)).chars().count(), NAME_MAX);
        assert_eq!(name("\u{202E}"), "Raye user");
    }
}
