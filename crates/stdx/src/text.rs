//! Positions in a text, as byte offsets on character boundaries.

/// Where the line of `at` starts.
pub fn line_start(text: &str, at: usize) -> usize {
    text.get(..at).and_then(|t| t.rfind('\n')).map_or(0, |i| i.saturating_add(1))
}

/// Where the line of `at` ends, before its line feed.
pub fn line_end(text: &str, at: usize) -> usize {
    text.get(at..).and_then(|t| t.find('\n')).map_or(text.len(), |i| at.saturating_add(i))
}

/// Like [`line_end`], after the line feed: where the next line starts.
pub fn next_line(text: &str, at: usize) -> usize {
    text.get(at..)
        .and_then(|t| t.find('\n'))
        .map_or(text.len(), |i| at.saturating_add(i).saturating_add(1))
}

/// The white space `line` starts with.
pub fn indent(line: &str) -> &str {
    line.strip_suffix(line.trim_start()).unwrap_or_default()
}

/// Where `part`, a slice of `text`, starts in it.
pub fn offset_in(text: &str, part: &str) -> usize {
    part.as_ptr().addr().saturating_sub(text.as_ptr().addr())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions() {
        let text = "ab\n  cd\nef";
        assert_eq!((line_start(text, 1), line_start(text, 3), line_start(text, 6)), (0, 3, 3));
        assert_eq!((line_end(text, 0), line_end(text, 9)), (2, 10));
        assert_eq!((next_line(text, 0), next_line(text, 9)), (3, 10));
        assert_eq!((indent("  cd"), indent("ef"), indent("   ")), ("  ", "", "   "));
        assert_eq!(offset_in(text, &text[5..7]), 5);
    }
}
