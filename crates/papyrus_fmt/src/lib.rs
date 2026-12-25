//! Formatter for Papyrus scripts.
//!
//! The formatter works on the lossless syntax tree of [`papyrus_parser`]: it
//! keeps every significant token and every comment, and only rewrites the
//! whitespace between them, and the spelling of keywords:
//!
//! - lines are indented by nesting: function and event bodies, `If`, `While`,
//!   `State` and full `Property` blocks;
//! - tokens are separated by one space, except around `.`, `,`, brackets,
//!   calls and unary operators;
//! - keywords get their canonical spelling (`endfunction` → `EndFunction`);
//!   names are kept as written: their spelling is a lint (`name-case`), as
//!   Creation Kit may bind some of them with case;
//! - runs of blank lines are collapsed, and blank lines at the start or the
//!   end of a block are removed;
//! - trailing whitespace is removed and the file ends with one line break.
//!
//! Attributes in comments keep code as written, like `#[rustfmt::skip]`:
//! `; #[fmt::skip]` the next declaration or statement, `; #![fmt::skip]` the whole
//! file. See [`papyrus_parser::attrs`].
//!
//! The fragments the Creation Kit generates, from `;BEGIN FRAGMENT CODE` to
//! `;END FRAGMENT CODE`, are kept as written, blank lines included: it finds
//! its code by these exact lines. Only the line breaks follow [`Newline`].
//!
//! Scripts with syntax errors are not formatted. The result is checked before
//! being returned: it must parse without errors and contain the same
//! significant tokens as the input.
//!
//! # Example
//!
//! ```
//! let out = papyrus_fmt::format("scriptname Foo\nfunction F()\nx=1\nendfunction\n", &Default::default());
//! assert_eq!(out.unwrap(), "ScriptName Foo\nFunction F()\n    x = 1\nEndFunction\n");
//! ```

use std::{borrow::Cow, fmt};

use papyrus_parser::{SyntaxKind, SyntaxNode, SyntaxToken, TextRange};
use stdx::num::to_usize;

/// How lines are indented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    /// One tab per level.
    Tabs,
    /// The given number of spaces per level.
    Spaces(u8),
}

/// The spelling of keywords, and of names for the `name-case` lint, named
/// like the `rename_all` cases of serde. Names start from their definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    /// Keywords: `PascalCase`, except the operator-like `as` and `extends`,
    /// which most scripts write in lowercase: `ScriptName Foo extends Quest`.
    /// Names: as defined.
    Canonical,
    /// As written.
    Preserve,
    /// `EndFunction`, `AutoReadOnly`, `As`, `Extends`.
    PascalCase,
    /// `endFunction`, `autoReadOnly`.
    CamelCase,
    /// `endfunction`, `autoreadonly`.
    Lowercase,
    /// `ENDFUNCTION`, `AUTOREADONLY`.
    Uppercase,
}

impl Case {
    /// The spelling of a name `written` in a script, defined as `defined`:
    /// `Canonical` is the definition, which `PascalCase` and `camelCase`
    /// start from too.
    pub fn name_spelling<'a>(self, defined: &'a str, written: &'a str) -> Cow<'a, str> {
        let first = |upper: bool| {
            let mut out = defined.to_owned();
            if let Some(c) = out.get_mut(..1) {
                if upper { c.make_ascii_uppercase() } else { c.make_ascii_lowercase() }
            }
            Cow::Owned(out)
        };
        match self {
            Case::Preserve => Cow::Borrowed(written),
            Case::Canonical => Cow::Borrowed(defined),
            Case::PascalCase => first(true),
            Case::CamelCase => first(false),
            Case::Lowercase => Cow::Owned(defined.to_ascii_lowercase()),
            Case::Uppercase => Cow::Owned(defined.to_ascii_uppercase()),
        }
    }

    /// The accepted names, for configuration files.
    pub const NAMES: [&'static str; 6] =
        ["canonical", "preserve", "PascalCase", "camelCase", "lowercase", "UPPERCASE"];
}

impl std::str::FromStr for Case {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.to_ascii_lowercase().replace(['_', '-'], "").as_str() {
            "canonical" => Case::Canonical,
            "preserve" => Case::Preserve,
            "pascalcase" => Case::PascalCase,
            "camelcase" => Case::CamelCase,
            "lowercase" => Case::Lowercase,
            "uppercase" => Case::Uppercase,
            _ => {
                return Err(format!(
                    "unknown case `{s}`, expected one of {}",
                    Case::NAMES.join(", ")
                ));
            }
        })
    }
}

/// The line break written by the formatter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Newline {
    /// The one the input uses (`\r\n` if it contains any).
    Auto,
    /// `\n`
    Lf,
    /// `\r\n`
    CrLf,
}

/// Formatting options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    /// Indentation of nested lines.
    pub indent: Indent,
    /// Spelling of keywords.
    pub keyword_case: Case,
    /// Spelling of single keywords, winning over `keyword_case`, keyed by the
    /// lowercase keyword: `{"as": "As"}`. Spellings that are not the keyword
    /// (ignoring case) are ignored.
    pub keyword_overrides: std::collections::BTreeMap<String, String>,
    /// Consecutive blank lines kept at most.
    pub max_blank_lines: usize,
    /// The line break.
    pub newline: Newline,
    /// End the file with a line break.
    pub final_newline: bool,
    /// Lines longer than this break with `\`, after commas and before `&&`,
    /// `||`, like `max_width` of rustfmt; `0` (the default) keeps lines as
    /// written.
    pub max_width: usize,
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions {
            indent: Indent::Spaces(4),
            keyword_case: Case::Canonical,
            keyword_overrides: Default::default(),
            max_blank_lines: 1,
            newline: Newline::Auto,
            final_newline: true,
            max_width: 0,
        }
    }
}

impl FormatOptions {
    /// The spelling of a keyword token.
    fn keyword_spelling<'t>(&self, kind: SyntaxKind, text: &'t str) -> Cow<'t, str> {
        if let Some(spelling) = self.keyword_overrides.get(&text.to_ascii_lowercase())
            && spelling.eq_ignore_ascii_case(text)
        {
            return Cow::Owned(spelling.clone());
        }
        let Some(pascal) = pascal_keyword(kind) else { return Cow::Borrowed(text) };
        match self.keyword_case {
            Case::Preserve => Cow::Borrowed(text),
            Case::Canonical => match kind {
                SyntaxKind::AS_KW | SyntaxKind::EXTENDS_KW => {
                    Cow::Owned(pascal.to_ascii_lowercase())
                }
                _ => Cow::Borrowed(pascal),
            },
            Case::PascalCase => Cow::Borrowed(pascal),
            Case::CamelCase => {
                let mut out = pascal.to_owned();
                out[..1].make_ascii_lowercase();
                Cow::Owned(out)
            }
            Case::Lowercase => Cow::Owned(pascal.to_ascii_lowercase()),
            Case::Uppercase => Cow::Owned(pascal.to_ascii_uppercase()),
        }
    }
}

/// Why a script was not formatted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// The script has syntax errors; formatting could make things worse.
    SyntaxErrors(usize),
    /// The formatted text would change the meaning of the script. This is a
    /// bug of the formatter; the input is left untouched.
    Unsafe(String),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::SyntaxErrors(n) => {
                write!(f, "not formatted: the script has {n} syntax errors")
            }
            FormatError::Unsafe(why) => write!(f, "not formatted: the result would differ ({why})"),
        }
    }
}

impl std::error::Error for FormatError {}

/// Formats a whole script.
pub fn format(text: &str, options: &FormatOptions) -> Result<String, FormatError> {
    let parse = papyrus_parser::parse(text);
    if !parse.errors().is_empty() {
        return Err(FormatError::SyntaxErrors(parse.errors().len()));
    }
    let root = parse.syntax_node();
    let newline = match options.newline {
        Newline::Auto if text.contains("\r\n") => "\r\n",
        Newline::Auto | Newline::Lf => "\n",
        Newline::CrLf => "\r\n",
    };

    let lines = split_lines(root.descendant_tokens());
    let attrs = papyrus_parser::attrs::attributes(root);
    let skip = |a: &papyrus_parser::attrs::Attribute<'_>| a.path.eq_ignore_ascii_case("fmt::skip");
    if attrs.iter().any(|a| a.inner && skip(a)) {
        return Ok(text.to_owned());
    }
    let skipped: Vec<TextRange> = attrs.iter().filter(|a| skip(a)).map(|a| a.target).collect();
    let fragment = fragment_lines(root, &lines);
    let mut kept = kept_lines(&lines, &skipped);
    kept.iter_mut().zip(&fragment).for_each(|(k, f)| *k |= f);
    let levels = indent_levels(&lines);
    let mut out = String::with_capacity(text.len().saturating_add(text.len() / 8));
    let mut pending_blank = 0usize;
    let mut written_any = false;

    let mut i = 0_usize;
    while let Some(line) = lines.get(i) {
        if line.is_blank() && !is_set(&fragment, i) {
            pending_blank = pending_blank.saturating_add(1);
            i = i.saturating_add(1);
            continue;
        }
        if written_any && pending_blank > 0 && keep_blank_lines(&lines, &levels, i) {
            for _ in 0..pending_blank.min(options.max_blank_lines) {
                out.push_str(newline);
            }
        }
        pending_blank = 0;
        // With `max_width`, a statement continued with `\` is laid out
        // again from one line: joined when it fits, broken where it does not.
        let end = (i.saturating_add(1)..lines.len())
            .find(|&j| !line_at(&lines, j).continues())
            .unwrap_or(lines.len());
        let joinable = options.max_width > 0
            && end > i.saturating_add(1)
            && (i..end).all(|j| !is_set(&kept, j))
            && lines
                .get(i..end)
                .unwrap_or_default()
                .iter()
                .flat_map(|l| &l.tokens)
                .all(|t| !t.kind().is_comment());
        if joinable {
            let tokens = lines
                .iter()
                .take(end)
                .skip(i)
                .enumerate()
                .flat_map(|(n, l)| {
                    // The indentation of the continuations goes too.
                    let skip = if n == 0 { 0 } else { 1 };
                    l.tokens
                        .iter()
                        .skip_while(move |t| skip == 1 && t.kind() == SyntaxKind::WHITESPACE)
                })
                .filter(|t| t.kind() != SyntaxKind::LINE_CONTINUATION)
                .copied()
                .collect();
            write_line(&mut out, &Line { tokens }, level_at(&levels, i), options, newline);
            out.push_str(newline);
            written_any = true;
            i = end;
            continue;
        }
        if is_set(&kept, i) {
            write_verbatim(&mut out, line);
        } else {
            write_line(&mut out, line, level_at(&levels, i), options, newline);
        }
        out.push_str(newline);
        written_any = true;
        i = i.saturating_add(1);
    }

    if !options.final_newline && out.ends_with(newline) {
        out.truncate(out.len().saturating_sub(newline.len()));
    }
    verify(text, root, &out)?;
    Ok(out)
}

fn is_set(flags: &[bool], i: usize) -> bool {
    flags.get(i).copied().unwrap_or(false)
}

/// The lines in the code of `#[fmt::skip]` attributes, kept as written.
fn kept_lines(lines: &[Line<'_>], skipped: &[TextRange]) -> Vec<bool> {
    lines
        .iter()
        .map(|l| {
            l.tokens.iter().find(|t| t.kind() != SyntaxKind::WHITESPACE).is_some_and(|t| {
                skipped.iter().any(|r| r.contains_inclusive(t.text_range().start()))
            })
        })
        .collect()
}

/// The lines of the fragments of the Creation Kit, the blank ones included.
fn fragment_lines(root: papyrus_parser::SyntaxNode<'_>, lines: &[Line<'_>]) -> Vec<bool> {
    let mut fragment = vec![false; lines.len()];
    for range in papyrus_parser::attrs::fragments(root) {
        let inside =
            |l: &Line<'_>| l.first().is_some_and(|t| range.contains(t.text_range().start()));
        if let (Some(first), Some(last)) =
            (lines.iter().position(inside), lines.iter().rposition(inside))
        {
            fragment.iter_mut().take(last.saturating_add(1)).skip(first).for_each(|f| *f = true);
        }
    }
    fragment
}

/// A line as written, but its line break.
fn write_verbatim(out: &mut String, line: &Line<'_>) {
    for tok in &line.tokens {
        match tok.kind() {
            // The token includes the line break, which the caller adds back.
            SyntaxKind::LINE_CONTINUATION => out.push('\\'),
            _ => out.push_str(tok.text()),
        }
    }
}

/// One physical line: its tokens without the line break.
struct Line<'a> {
    tokens: Vec<SyntaxToken<'a>>,
}

impl<'a> Line<'a> {
    fn significant(&self) -> impl Iterator<Item = &SyntaxToken<'a>> {
        self.tokens.iter().filter(|t| t.kind() != SyntaxKind::WHITESPACE)
    }

    fn first(&self) -> Option<SyntaxToken<'a>> {
        self.significant().next().copied()
    }

    fn is_blank(&self) -> bool {
        self.first().is_none()
    }

    /// Only comments: the line takes the indentation of its surroundings.
    fn is_comment_only(&self) -> bool {
        self.significant().all(|t| t.kind().is_comment()) && !self.is_blank()
    }

    /// Starts with a keyword closing a block, like `EndIf`.
    fn closes_block(&self) -> bool {
        !self.is_comment_only() && self.first().is_some_and(|t| is_closer(t.kind()))
    }

    /// The line continues a previous one after a `\`.
    fn continues(&self) -> bool {
        self.tokens.first().is_some_and(|t| {
            t.prev_token().is_some_and(|p| p.kind() == SyntaxKind::LINE_CONTINUATION)
        })
    }
}

/// Splits tokens at line breaks. A line continuation token ends its physical
/// line too, but stays on it.
fn split_lines<'a>(tokens: impl Iterator<Item = SyntaxToken<'a>>) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let mut current = Vec::new();
    for tok in tokens {
        if tok.kind() != SyntaxKind::NEWLINE {
            current.push(tok);
        }
        if matches!(tok.kind(), SyntaxKind::NEWLINE | SyntaxKind::LINE_CONTINUATION) {
            lines.push(Line { tokens: std::mem::take(&mut current) });
        }
    }
    lines.push(Line { tokens: current });
    lines
}

/// Keywords that close a block and sit at the level of its opener.
fn is_closer(kind: SyntaxKind) -> bool {
    use SyntaxKind::*;
    matches!(
        kind,
        ENDIF_KW
            | ELSEIF_KW
            | ELSE_KW
            | ENDWHILE_KW
            | ENDFUNCTION_KW
            | ENDEVENT_KW
            | ENDPROPERTY_KW
            | ENDSTATE_KW
    )
}

/// The nesting level of a token that starts a line: the number of enclosing
/// bodies (`BLOCK`s), plus one for declarations inside a state or a full
/// property (but not for the header and end keyword of the state or property).
fn token_level(tok: SyntaxToken<'_>) -> usize {
    use SyntaxKind::*;
    let mut level = 0_usize;
    let mut child_kind = None;
    for anc in tok.ancestors() {
        match anc.kind() {
            BLOCK => level = level.saturating_add(1),
            STATE | PROPERTY
                if matches!(child_kind, Some(FUNCTION | EVENT | VAR_DECL | PROPERTY | IMPORT)) =>
            {
                level = level.saturating_add(1);
            }
            _ => {}
        }
        child_kind = Some(anc.kind());
    }
    level
}

fn indent_levels(lines: &[Line<'_>]) -> Vec<usize> {
    let mut levels: Vec<usize> = lines.iter().map(|l| l.first().map_or(0, token_level)).collect();
    // Continuation lines are one level deeper than the line they continue.
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.continues() {
            let level = level_at(&levels, statement_start(lines, i)).saturating_add(1);
            set_level(&mut levels, i, level);
        }
    }
    // Comment lines take the level of what they document: a `{ doc }` the
    // level of the declaration above it, other comments the level of the
    // next code line (one deeper before a closing keyword: the comment is the
    // last line of the block).
    for i in (0..lines.len()).rev() {
        if !line_at(lines, i).is_comment_only() || line_at(lines, i).continues() {
            continue;
        }
        let is_doc = line_at(lines, i).first().is_some_and(|t| t.kind() == SyntaxKind::DOC_COMMENT);
        let level = if is_doc {
            (0..i)
                .rev()
                .find(|&j| !line_at(lines, j).is_blank() && !line_at(lines, j).is_comment_only())
                // The first line of a declaration continued with `\`.
                .map_or(0, |j| level_at(&levels, statement_start(lines, j)))
        } else {
            match lines.iter().enumerate().skip(i.saturating_add(1)).find(|(_, l)| !l.is_blank()) {
                Some((j, next)) => {
                    level_at(&levels, j).saturating_add(usize::from(next.closes_block()))
                }
                None => 0,
            }
        };
        set_level(&mut levels, i, level);
    }
    levels
}

/// Blank lines before line `i` are kept unless they open or close a block.
fn keep_blank_lines(lines: &[Line<'_>], levels: &[usize], i: usize) -> bool {
    let Some(prev) = (0..i).rev().find(|&j| !line_at(lines, j).is_blank()) else { return false };
    // The first line of a statement continued with `\`.
    let prev = statement_start(lines, prev);
    let opens =
        level_at(levels, i) > level_at(levels, prev) && !line_at(lines, prev).is_comment_only();
    !line_at(lines, i).closes_block() && !opens
}

/// The line `i`; an empty one if there is none.
fn line_at<'l, 'a>(lines: &'l [Line<'a>], i: usize) -> &'l Line<'a> {
    static NONE: Line<'static> = Line { tokens: Vec::new() };
    lines.get(i).unwrap_or(&NONE)
}

fn level_at(levels: &[usize], i: usize) -> usize {
    levels.get(i).copied().unwrap_or(0)
}

fn set_level(levels: &mut [usize], i: usize, level: usize) {
    if let Some(slot) = levels.get_mut(i) {
        *slot = level;
    }
}

/// The first line of the statement of line `i`, which `\` may continue.
fn statement_start(lines: &[Line<'_>], i: usize) -> usize {
    (1..=i).rev().find(|&i| !line_at(lines, i).continues()).unwrap_or(0)
}

/// The indentation of `level`.
fn indentation(level: usize, options: &FormatOptions) -> String {
    match options.indent {
        Indent::Tabs => "\t".repeat(level),
        Indent::Spaces(n) => " ".repeat(level.saturating_mul(to_usize(n))),
    }
}

/// The display width of a line, tabs counting as one indentation level.
fn width(s: &str, options: &FormatOptions) -> usize {
    let tab = match options.indent {
        Indent::Spaces(n) => to_usize(n),
        Indent::Tabs => 4,
    };
    s.chars().map(|c| if c == '\t' { tab } else { 1 }).sum()
}

fn write_line(
    out: &mut String,
    line: &Line<'_>,
    level: usize,
    options: &FormatOptions,
    newline: &str,
) {
    let mut buf = indentation(level, options);
    if let Some(split) = split_attribute(line, &buf, options, newline) {
        out.push_str(&split);
        return;
    }
    // Where the line may break when too long: after commas, before `&&`
    // and `||`.
    let mut breaks = Vec::new();
    write_tokens(&mut buf, line, options, &mut breaks);
    let breakable = !line
        .tokens
        .iter()
        .any(|t| matches!(t.kind(), SyntaxKind::LINE_COMMENT | SyntaxKind::LINE_CONTINUATION));
    if options.max_width == 0 || !breakable || width(&buf, options) <= options.max_width {
        out.push_str(&buf);
        return;
    }
    // Like rustfmt: lines over `max_width` break, here with `\`, and the
    // continuations are one level deeper.
    // A line continuing another is already one level deeper.
    let continuation =
        indentation(if line.continues() { level } else { level.saturating_add(1) }, options);
    let mut start = 0;
    let mut prefix_width = 0_usize;
    loop {
        let fits = |p: usize| {
            prefix_width.saturating_add(width(&buf[start..p], options)).saturating_add(2)
                <= options.max_width
        };
        if prefix_width.saturating_add(width(&buf[start..], options)) <= options.max_width {
            break;
        }
        let candidates = || breaks.iter().copied().filter(|&p| p > start && p < buf.len());
        let Some(at) = candidates().rfind(|&p| fits(p)).or_else(|| candidates().next()) else {
            break;
        };
        out.push_str(buf[start..at].trim_end());
        out.push_str(" \\");
        out.push_str(newline);
        out.push_str(&continuation);
        start = buf.len().saturating_sub(buf[at..].trim_start().len());
        prefix_width = width(&continuation, options);
    }
    out.push_str(&buf[start..]);
}

/// The parts of a normalized attribute with arguments:
/// `; #[allow(a, b)] why` → (`; #[allow(`, [`a`, `b`], `why`).
fn attribute_parts(attr: &str) -> Option<(&str, Vec<&str>, &str)> {
    let (attr, reason) = attr.split_once(")]")?;
    let open = attr.find('(')?;
    let (prefix, args) = attr.split_at_checked(open.checked_add(1)?)?;
    let args = args.split(", ").filter(|a| !a.is_empty()).collect();
    Some((prefix, args, reason.trim()))
}

/// An attribute alone on its line over `max_width`: one attribute per line,
/// its arguments spread over them, the reason on the last one.
fn split_attribute(
    line: &Line<'_>,
    indent: &str,
    options: &FormatOptions,
    newline: &str,
) -> Option<String> {
    if options.max_width == 0 || !line.is_comment_only() {
        return None;
    }
    let comment = line.first()?;
    let attr = papyrus_parser::attrs::normalize(comment.text())?;
    if width(indent, options).saturating_add(width(&attr, options)) <= options.max_width {
        return None;
    }
    let (prefix, args, rest) = attribute_parts(&attr)?;
    let fits = |chunk: &[&str], last: bool| {
        let reason = if last && !rest.is_empty() { rest.len().saturating_add(1) } else { 0 };
        [width(indent, options), prefix.len(), chunk.join(", ").len(), 2, reason]
            .iter()
            .sum::<usize>()
            <= options.max_width
    };
    let mut chunks: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for arg in args {
        current.push(arg);
        if current.len() > 1 && !fits(&current, false) {
            current.pop();
            chunks.push(std::mem::replace(&mut current, vec![arg]));
        }
    }
    chunks.push(current);
    if chunks.len() < 2 {
        return None;
    }
    let count = chunks.len();
    let lines: Vec<String> = chunks
        .iter()
        .enumerate()
        .map(|(i, chunk)| {
            let reason = if i.saturating_add(1) == count && !rest.is_empty() {
                format!(" {rest}")
            } else {
                String::new()
            };
            format!("{indent}{prefix}{})]{reason}", chunk.join(", "))
        })
        .collect();
    Some(lines.join(newline))
}

fn write_tokens(
    out: &mut String,
    line: &Line<'_>,
    options: &FormatOptions,
    breaks: &mut Vec<usize>,
) {
    let mut prev: Option<SyntaxToken<'_>> = None;
    let mut pending_ws: Option<&str> = None;
    for tok in &line.tokens {
        let kind = tok.kind();
        if kind == SyntaxKind::WHITESPACE {
            pending_ws = Some(tok.text());
            continue;
        }
        if let Some(p) = prev {
            if kind == SyntaxKind::LINE_COMMENT || kind == SyntaxKind::LINE_CONTINUATION {
                // Keep the alignment of trailing comments.
                match pending_ws {
                    Some(ws) if !ws.is_empty() && kind == SyntaxKind::LINE_COMMENT => {
                        out.push_str(ws)
                    }
                    _ => out.push(' '),
                }
            } else {
                if matches!(kind, SyntaxKind::AMP2 | SyntaxKind::PIPE2) {
                    breaks.push(out.len());
                }
                if needs_space(p, *tok) {
                    out.push(' ');
                }
            }
        }
        pending_ws = None;
        match kind {
            // The token includes the line break, which the caller adds back.
            SyntaxKind::LINE_CONTINUATION => out.push('\\'),
            SyntaxKind::LINE_COMMENT => match papyrus_parser::attrs::normalize(tok.text()) {
                Some(attr) => out.push_str(&attr),
                None => out.push_str(tok.text()),
            },
            _ if kind.is_keyword() => out.push_str(&options.keyword_spelling(kind, tok.text())),
            _ => out.push_str(tok.text()),
        }
        if kind == SyntaxKind::COMMA {
            breaks.push(out.len());
        }
        prev = Some(*tok);
    }
}

/// Whether one space separates two adjacent tokens of a line.
fn needs_space(prev: SyntaxToken<'_>, next: SyntaxToken<'_>) -> bool {
    use SyntaxKind::*;
    let (p, n) = (prev.kind(), next.kind());
    if matches!(n, COMMA | R_PAREN | R_BRACK | DOT) || matches!(p, L_PAREN | L_BRACK | DOT) {
        return false;
    }
    let is_prefix_op =
        matches!(p, MINUS | BANG) && prev.parent().is_some_and(|n| n.kind() == PREFIX_EXPR);
    if is_prefix_op {
        return false;
    }
    match n {
        // Calls and parameter lists: `Foo(`; grouping keeps the space: `If (`.
        L_PAREN => !matches!(p, IDENT | R_PAREN | R_BRACK),
        // Indexing and array types: `a[0]`, `Int[]`, `New Int[5]`.
        L_BRACK => !(matches!(p, IDENT | R_PAREN | R_BRACK) || p.is_primitive_type()),
        _ => true,
    }
}

/// The `PascalCase` spelling of a keyword.
pub fn pascal_keyword(kind: SyntaxKind) -> Option<&'static str> {
    use SyntaxKind::*;
    Some(match kind {
        AS_KW => "As",
        AUTO_KW => "Auto",
        AUTOREADONLY_KW => "AutoReadOnly",
        BOOL_KW => "Bool",
        ELSE_KW => "Else",
        ELSEIF_KW => "ElseIf",
        ENDEVENT_KW => "EndEvent",
        ENDFUNCTION_KW => "EndFunction",
        ENDIF_KW => "EndIf",
        ENDPROPERTY_KW => "EndProperty",
        ENDSTATE_KW => "EndState",
        ENDWHILE_KW => "EndWhile",
        EVENT_KW => "Event",
        EXTENDS_KW => "Extends",
        FALSE_KW => "False",
        FLOAT_KW => "Float",
        FUNCTION_KW => "Function",
        GLOBAL_KW => "Global",
        IF_KW => "If",
        IMPORT_KW => "Import",
        INT_KW => "Int",
        NATIVE_KW => "Native",
        NEW_KW => "New",
        NONE_KW => "None",
        PARENT_KW => "Parent",
        PROPERTY_KW => "Property",
        RETURN_KW => "Return",
        SCRIPTNAME_KW => "ScriptName",
        SELF_KW => "Self",
        STATE_KW => "State",
        STRING_KW => "String",
        TRUE_KW => "True",
        WHILE_KW => "While",
        _ => return None,
    })
}

/// Checks that `formatted` parses and has the same significant tokens and
/// comments as `original` (keywords and names compared ignoring case), whose tree
/// is `root`.
fn verify(original: &str, root: SyntaxNode<'_>, formatted: &str) -> Result<(), FormatError> {
    let after = papyrus_parser::parse(formatted);
    if let Some(e) = after.errors().first() {
        return Err(FormatError::Unsafe(format!("syntax error {}", e.message())));
    }
    let same = |(k, a): &(SyntaxKind, Cow<'_, str>), (l, b): &(SyntaxKind, Cow<'_, str>)| {
        k == l
            && if k.is_keyword() || *k == SyntaxKind::IDENT {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
    };
    let (mut a, mut b) = (significant_tokens(original), significant_tokens(formatted));
    let mut at = 0_usize;
    loop {
        match (a.next(), b.next()) {
            (None, None) => break,
            (Some(a), Some(b)) if same(&a, &b) => at = at.saturating_add(1),
            _ => return Err(FormatError::Unsafe(format!("token {at} changed"))),
        }
    }
    // Statements must stay on their lines: compare the line structure too.
    if root.descendants().count() != after.syntax_node().descendants().count() {
        return Err(FormatError::Unsafe("the syntax tree changed".to_owned()));
    }
    Ok(())
}

/// The tokens the format must keep: all but the white space and the line breaks.
fn significant_tokens(text: &str) -> impl Iterator<Item = (SyntaxKind, Cow<'_, str>)> {
    papyrus_lexer::Lexer::new(text)
        .map(|t| (SyntaxKind::from_token(t.kind), t.text))
        .filter(|(k, _)| {
            !matches!(
                k,
                SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::LINE_CONTINUATION
            )
        })
        .flat_map(|(k, text)| {
            let attr = (k == SyntaxKind::LINE_COMMENT)
                .then(|| papyrus_parser::attrs::normalize(text))
                .flatten();
            let mut parts = Vec::new();
            let whole = match attr {
                None => Some(Cow::Borrowed(text)),
                Some(attr) => match attribute_parts(&attr) {
                    // An attribute: one entry per argument, as long ones are
                    // split over several lines.
                    Some((prefix, args, rest)) => {
                        parts.extend(args.iter().map(|a| Cow::Owned(format!("{prefix}{a})]"))));
                        (!rest.is_empty()).then(|| Cow::Owned(rest.to_owned()))
                    }
                    None => Some(Cow::Owned(attr)),
                },
            };
            parts.into_iter().chain(whole).map(move |text| (k, text))
        })
}

#[cfg(test)]
mod tests;
