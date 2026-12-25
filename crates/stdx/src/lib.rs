//! Helpers missing from the standard library, without dependencies and
//! without any knowledge of Papyrus.

pub mod num;
pub mod text;

/// The Levenshtein distance of `a` and `b`, in characters.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    // The distances of the start of `a` read so far to `b` up to each character;
    // `first` is the one to nothing.
    let mut row: Vec<usize> = (1..=b.len()).collect();
    let mut first = 0_usize;
    for ca in a.chars() {
        let mut diagonal = first;
        first = first.saturating_add(1);
        let mut left = first;
        for (above, &cb) in row.iter_mut().zip(&b) {
            let cost = diagonal.saturating_add(usize::from(ca != cb));
            diagonal = *above;
            left = cost.min(left.saturating_add(1)).min(above.saturating_add(1));
            *above = left;
        }
    }
    row.last().copied().unwrap_or(first)
}

/// The `candidates` closest to `word`, ignoring ASCII case, without
/// duplicates: likely what was meant by a typo. Empty when none is close: at
/// most a third of the length of `word` differs (one character at least).
pub fn closest_matches<'a>(
    word: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Vec<&'a str> {
    let word = word.to_ascii_lowercase();
    let limit = (word.chars().count() / 3).max(1);
    let mut best = Vec::new();
    let mut best_distance = limit.saturating_add(1);
    for candidate in candidates {
        let distance = edit_distance(&word, &candidate.to_ascii_lowercase());
        if distance < best_distance {
            best_distance = distance;
            best.clear();
        }
        if distance == best_distance && !best.contains(&candidate) {
            best.push(candidate);
        }
    }
    best
}

/// Paths left out by patterns, each relative to the directory of its file:
///
/// - `*` is any text of a name, `?` one character, `**` any directories;
/// - a pattern with a `/`, except at the end, starts at that directory; without,
///   it matches at any depth;
/// - a directory leaves out what is below it; a `/` at the end matches directories
///   only.
///
/// ASCII case is ignored, as on Windows, where the scripts of the game are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathExcludes {
    patterns: Vec<(Vec<String>, String)>,
}

impl PathExcludes {
    /// Adds `pattern`, relative to the directory `base`.
    pub fn add(&mut self, base: &std::path::Path, pattern: &str) {
        self.patterns.push((components(base), pattern.replace('\\', "/").to_ascii_lowercase()));
    }

    /// Whether `path`, of a file, is left out.
    pub fn matches(&self, path: &std::path::Path) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let path = components(path);
        self.patterns.iter().any(|(base, pattern)| {
            path.strip_prefix(base.as_slice()).is_some_and(|rest| pattern_matches(pattern, rest))
        })
    }
}

/// The lowercase components of `path`, made absolute.
fn components(path: &std::path::Path) -> Vec<String> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    path.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect()
}

fn pattern_matches(pattern: &str, path: &[String]) -> bool {
    let directories_only = pattern.ends_with('/');
    let pattern = pattern.trim_end_matches('/');
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let anchored = pattern.contains('/');
    let mut segments: Vec<&str> = pattern.trim_start_matches('/').split('/').collect();
    if !anchored {
        segments.insert(0, "**");
    }
    let last = path.len().saturating_sub(usize::from(directories_only));
    (1..=last).any(|n| path.get(..n).is_some_and(|path| segments_match(&segments, path)))
}

/// `items`, then without its first one, ..., then nothing.
fn tails<T>(items: &[T]) -> impl Iterator<Item = &[T]> {
    (0..=items.len()).filter_map(|skip| items.get(skip..))
}

fn segments_match(segments: &[&str], path: &[String]) -> bool {
    match segments.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => tails(path).any(|tail| segments_match(rest, tail)),
        Some((first, rest)) => path
            .split_first()
            .is_some_and(|(name, tail)| name_matches(first, name) && segments_match(rest, tail)),
    }
}

fn name_matches(glob: &str, name: &str) -> bool {
    fn go(glob: &[char], name: &[char]) -> bool {
        match glob.split_first() {
            None => name.is_empty(),
            Some(('*', rest)) => tails(name).any(|tail| go(rest, tail)),
            Some((c, rest)) => name
                .split_first()
                .is_some_and(|(first, tail)| (*c == '?' || c == first) && go(rest, tail)),
        }
    }
    go(&glob.chars().collect::<Vec<_>>(), &name.chars().collect::<Vec<_>>())
}

/// A time in seconds since 1970, from seconds since 1970 or a UTC date,
/// `2024-01-31` or `2024-01-31T12:00:00` (`Z` and a space for `T` allowed).
pub fn parse_unix_time(text: &str) -> Result<i64, String> {
    let bad = || {
        format!(
            "bad time `{text}`: expected seconds since 1970 or a date like 2024-01-31T12:00:00Z"
        )
    };
    let text = text.trim();
    if let Ok(secs) = text.parse::<i64>() {
        return if secs >= 0 { Ok(secs) } else { Err(bad()) };
    }
    let text = text.strip_suffix(['Z', 'z']).unwrap_or(text);
    let (date, time) = text.split_once(['T', 't', ' ']).unwrap_or((text, "00:00:00"));
    let num = |s: &str| s.parse::<i64>().ok().filter(|_| s.bytes().all(|b| b.is_ascii_digit()));
    let date: Vec<i64> = date.split('-').map(num).collect::<Option<_>>().ok_or_else(bad)?;
    let time: Vec<i64> = time.split(':').map(num).collect::<Option<_>>().ok_or_else(bad)?;
    let (&[y, m, d], &[hh, mm, ss]) = (date.as_slice(), time.as_slice()) else {
        return Err(bad());
    };
    let days_in_month = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if y < 1970 || !(1..=12).contains(&m) || !(1..=days_in_month).contains(&d) {
        return Err(bad());
    }
    if hh > 23 || mm > 59 || ss > 59 {
        return Err(bad());
    }
    unix_time([y, m, d], [hh, mm, ss]).ok_or_else(bad)
}

/// The seconds from 1970 to a valid UTC date and time; `None` past the range of
/// an `i64`.
fn unix_time([y, m, d]: [i64; 3], [hh, mm, ss]: [i64; 3]) -> Option<i64> {
    /// `a * b + c`
    fn mul_add(a: i64, b: i64, c: i64) -> Option<i64> {
        a.checked_mul(b)?.checked_add(c)
    }
    // Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant). The
    // years start in March: leap days are at the end.
    let (y, m) =
        if m <= 2 { (y.checked_sub(1)?, m.checked_add(9)?) } else { (y, m.checked_sub(3)?) };
    let (era, year_of_era) = (y.div_euclid(400), y.rem_euclid(400));
    let day_of_year = (mul_add(153, m, 2)? / 5).checked_add(d)?.checked_sub(1)?;
    let leap_days = (year_of_era / 4).checked_sub(year_of_era / 100)?;
    let day_of_era = mul_add(year_of_era, 365, leap_days)?.checked_add(day_of_year)?;
    let days = mul_add(era, 146_097, day_of_era)?.checked_sub(719_468)?;
    mul_add(mul_add(mul_add(days, 24, hh)?, 60, mm)?, 60, ss)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn excluded(pattern: &str, path: &str) -> bool {
        let base = std::env::temp_dir().join("excludes");
        let mut excludes = PathExcludes::default();
        excludes.add(&base, pattern);
        excludes.matches(&base.join(path))
    }

    #[test]
    fn exclude_patterns() {
        // Names match at any depth.
        assert!(excluded("Gen.psc", "Gen.psc"));
        assert!(excluded("Gen.psc", "a/b/gen.PSC"));
        assert!(excluded("*_gen.psc", "a/x_gen.psc"));
        assert!(excluded("vendor", "a/vendor/b/X.psc"));
        assert!(!excluded("Gen.psc", "Gen2.psc"));

        // With a `/`: from the directory of the file.
        assert!(excluded("src/vendor", "src/vendor/X.psc"));
        assert!(excluded("./src/vendor", "src/vendor/X.psc"));
        assert!(excluded("/X.psc", "X.psc"));
        assert!(!excluded("/X.psc", "a/X.psc"));
        assert!(!excluded("src/vendor", "a/src/vendor/X.psc"));

        // Wildcards.
        assert!(excluded("src/**", "src/a/b/X.psc"));
        assert!(excluded("src/**/X.psc", "src/X.psc"));
        assert!(excluded("src/**/X.psc", "src/a/b/X.psc"));
        assert!(excluded("**/gen/*.psc", "a/gen/X.psc"));
        assert!(excluded("src/?.psc", "src/X.psc"));
        assert!(!excluded("src/*.psc", "src/a/X.psc"));
        assert!(!excluded("src/?.psc", "src/XY.psc"));

        // A `/` at the end: directories only. Windows separators.
        assert!(excluded("vendor/", "vendor/X.psc"));
        assert!(!excluded("X.psc/", "X.psc"));
        assert!(excluded("src\\vendor", "src/vendor/X.psc"));
    }

    #[test]
    fn excludes_are_relative_to_their_directory() {
        let base = std::env::temp_dir().join("excludes");
        let mut excludes = PathExcludes::default();
        assert!(!excludes.matches(&base.join("X.psc")));
        excludes.add(&base.join("a"), "X.psc");
        assert!(excludes.matches(&base.join("a/b/X.psc")));
        assert!(!excludes.matches(&base.join("c/X.psc")));

        // Relative paths are of the current directory.
        let mut here = PathExcludes::default();
        here.add(&std::env::current_dir().unwrap(), "X.psc");
        assert!(here.matches(Path::new("./a/X.psc")));
    }

    #[test]
    fn unix_times() {
        assert_eq!(parse_unix_time("1970-01-01"), Ok(0));
        assert_eq!(parse_unix_time("2024-02-29T12:34:56Z"), Ok(1_709_210_096));
        assert_eq!(parse_unix_time("2000-03-01 00:00:01"), Ok(951_868_801));
        assert!(parse_unix_time("2023-02-29").is_err());
        assert!(parse_unix_time("9000000000000000000-01-01").is_err(), "out of range");
    }

    #[test]
    fn distances() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(edit_distance("busy", "busy"), 0);
        assert_eq!(edit_distance("bussy", "busy"), 1);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("あい", "あう"), 1);
    }

    #[test]
    fn closest() {
        let states = ["Busy", "Idle", "Waiting", "Busy"];
        assert_eq!(closest_matches("bussy", states), ["Busy"]);
        assert_eq!(closest_matches("IDEL", states), ["Idle"]);
        assert_eq!(closest_matches("Waitng", states), ["Waiting"]);
        assert_eq!(closest_matches("Nothing Like It", states), Vec::<&str>::new());
        // Ties are all kept; only the closest count.
        assert_eq!(closest_matches("bat", ["bad", "bar", "bats!"]), ["bad", "bar"]);
    }
}
