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

/// Whether `text` starts with `prefix`, ignoring ASCII case.
pub fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    let start = text.as_bytes().get(..prefix.len());
    start.is_some_and(|s| s.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// Whether `text` contains `needle`, ignoring ASCII case, without a lowercase copy.
pub fn contains_ignore_case(text: &str, needle: &str) -> bool {
    /// As many bytes as compilers compare at once.
    const CHUNK: usize = 32;
    let (text, needle) = (text.as_bytes(), needle.as_bytes());
    let (Some(first), Some((last, before_last))) = (needle.first(), needle.split_last()) else {
        return true;
    };
    let Some(ends) = text.get(before_last.len()..) else { return false };
    let candidate = |(start, end): (&u8, &u8)| {
        // `&`, not `&&`: no branch, for the comparison of whole chunks.
        start.eq_ignore_ascii_case(first) & end.eq_ignore_ascii_case(last)
    };
    text.chunks(CHUNK).zip(ends.chunks(CHUNK)).enumerate().any(|(i, (starts, ends))| {
        // First whether the chunk has a candidate at all: most have none.
        starts.iter().zip(ends).fold(false, |found, pair| found | candidate(pair))
            && starts.iter().zip(ends).enumerate().any(|(j, pair)| {
                let at = i.saturating_mul(CHUNK).saturating_add(j);
                candidate(pair)
                    && (text.get(at..).and_then(|t| t.get(..needle.len())))
                        .is_some_and(|t| t.eq_ignore_ascii_case(needle))
            })
    })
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

    #[test]
    fn starts() {
        assert!(starts_with_ignore_case("Actor", "aCT"));
        assert!(starts_with_ignore_case("Actor", ""));
        assert!(!starts_with_ignore_case("Act", "Actor"));
        assert!(!starts_with_ignore_case("日本", "日a"));
    }

    #[test]
    fn contains() {
        // On both sides of the limits of the chunks.
        for before in 0..70 {
            let text = format!("{}Actor{}", "a".repeat(before), "r".repeat(before % 3));
            assert!(contains_ignore_case(&text, "aCTOR"), "{before}");
            assert!(!contains_ignore_case(&text, "actors"), "{before}");
        }
        assert!(contains_ignore_case("", ""));
        assert!(contains_ignore_case("abc", ""));
        assert!(contains_ignore_case("aXc", "x"));
        assert!(!contains_ignore_case("ab", "abc"));
        assert!(contains_ignore_case("日本Actor", "actor"));
    }
}
