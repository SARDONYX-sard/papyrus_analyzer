//! Document outline and workspace-wide symbol search.

use std::fmt::Write as _;

use papyrus_intern::Name;
use papyrus_parser::TextRange;

use crate::{
    FileId, Workspace,
    flags::FlagTable,
    index::{Member, MemberKind, ScriptIndex},
};

/// The kind of a symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    /// A script.
    Script,
    /// A function.
    Function,
    /// An event.
    Event,
    /// A property.
    Property,
    /// A script variable.
    Variable,
    /// A state.
    State,
    /// A flag of the flags file.
    Flag,
}

impl From<MemberKind> for SymbolKind {
    fn from(kind: MemberKind) -> SymbolKind {
        match kind {
            MemberKind::Function => SymbolKind::Function,
            MemberKind::Event => SymbolKind::Event,
            MemberKind::Property => SymbolKind::Property,
            MemberKind::Variable => SymbolKind::Variable,
            MemberKind::State => SymbolKind::State,
        }
    }
}

/// A node of the document outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSymbol {
    /// The name.
    pub name: String,
    /// The signature.
    pub detail: Option<String>,
    /// The kind.
    pub kind: SymbolKind,
    /// The whole declaration.
    pub full_range: TextRange,
    /// The declaring name.
    pub focus_range: TextRange,
    /// Nested symbols.
    pub children: Vec<DocumentSymbol>,
}

/// The outline of a file: the script, containing its declarations.
pub fn document_symbols(ws: &Workspace, file: FileId) -> Vec<DocumentSymbol> {
    let data = ws.file(file);
    let index: &ScriptIndex = &data.index;
    let symbol = |m: &Member| DocumentSymbol {
        name: m.name.to_string(),
        detail: Some(m.signature()),
        kind: m.kind.into(),
        full_range: m.full_range,
        focus_range: m.name_range,
        children: Vec::new(),
    };

    let mut top: Vec<DocumentSymbol> = Vec::new();
    for m in index.members.iter() {
        let sym = symbol(m);
        if let Some(prop) = m.property {
            // Accessor: nest under its property, which may itself be in a state.
            if let Some(parent) = find_last(&mut top, SymbolKind::Property, prop.as_str()) {
                parent.children.push(sym);
                continue;
            }
        }
        if let Some(state) = m.state {
            let parent = top.iter_mut().rev().find(|t| {
                t.kind == SymbolKind::State && t.name.eq_ignore_ascii_case(state.as_str())
            });
            if let Some(parent) = parent {
                parent.children.push(sym);
                continue;
            }
        }
        top.push(sym);
    }

    let Some(name) = index.name else { return top };
    let focus = index.name_range.unwrap_or_default();
    let end = top.iter().map(|s| s.full_range.end()).max().unwrap_or(focus.end()).max(focus.end());
    let mut detail = format!("ScriptName {name}");
    if let Some(ext) = index.extends {
        let _ = write!(detail, " extends {ext}");
    }
    crate::index::render_flags(&mut detail, index.flags, &index.user_flags);
    vec![DocumentSymbol {
        name: name.to_string(),
        detail: Some(detail),
        kind: SymbolKind::Script,
        full_range: TextRange::new(0.into(), end),
        focus_range: focus,
        children: top,
    }]
}

/// The outline of the flags file.
pub fn flag_file_symbols(flags: &FlagTable) -> Vec<DocumentSymbol> {
    flags
        .defs
        .iter()
        .map(|d| DocumentSymbol {
            name: d.name.to_string(),
            detail: Some(d.signature()),
            kind: SymbolKind::Flag,
            full_range: d.full_range,
            focus_range: d.name_range,
            children: Vec::new(),
        })
        .collect()
}

/// The last symbol of `kind` named `name`, searching nested symbols too.
fn find_last<'s>(
    symbols: &'s mut [DocumentSymbol],
    kind: SymbolKind,
    name: &str,
) -> Option<&'s mut DocumentSymbol> {
    for sym in symbols.iter_mut().rev() {
        if sym.kind == kind && sym.name.eq_ignore_ascii_case(name) {
            return Some(sym);
        }
        if sym.kind == SymbolKind::State
            && let Some(found) = find_last(&mut sym.children, kind, name)
        {
            return Some(found);
        }
    }
    None
}

/// A symbol found by [`workspace_symbols`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSymbol {
    /// The name.
    pub name: String,
    /// The kind.
    pub kind: SymbolKind,
    /// The declaring script.
    pub container: Option<String>,
    /// The file.
    pub file: FileId,
    /// The declaring name.
    pub range: TextRange,
}

/// Searches scripts and their declarations whose name fuzzily matches `query`.
pub fn workspace_symbols(ws: &Workspace, query: &str, limit: usize) -> Vec<WorkspaceSymbol> {
    /// A match, without texts: most are dropped by `limit`.
    struct Match {
        score: u32,
        name: Name,
        kind: SymbolKind,
        container: Option<Name>,
        file: FileId,
        range: TextRange,
    }
    let mut found: Vec<Match> = Vec::new();
    for (file, data) in ws.files().filter(|(_, f)| f.origin != crate::Origin::Outside) {
        let index = &data.index;
        if let (Some(name), Some(range)) = (index.name, index.name_range)
            && let Some(score) = fuzzy_score(name.as_str(), query)
        {
            let kind = SymbolKind::Script;
            found.push(Match { score, name, kind, container: None, file, range });
        }
        for m in index.members.iter().filter(|m| m.property.is_none()) {
            if let Some(score) = fuzzy_score(m.name.as_str(), query) {
                found.push(Match {
                    score: score.saturating_add(1),
                    name: m.name,
                    kind: m.kind.into(),
                    container: index.name,
                    file,
                    range: m.name_range,
                });
            }
        }
    }
    found.sort_by_key(|m| (m.score, m.name.as_str().len()));
    (found.into_iter().take(limit))
        .map(|m| WorkspaceSymbol {
            name: m.name.to_string(),
            kind: m.kind,
            container: m.container.map(|n| n.to_string()),
            file: m.file,
            range: m.range,
        })
        .collect()
}

/// Scores `name` against `query`, ignoring ASCII case: lower is better, `None` if
/// the query is not a subsequence of the name.
fn fuzzy_score(name: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(10);
    }
    if name.eq_ignore_ascii_case(query) {
        return Some(0);
    }
    let start = name.as_bytes().get(..query.len());
    if start.is_some_and(|s| s.eq_ignore_ascii_case(query.as_bytes())) {
        return Some(2);
    }
    // A subsequence first: most names are not, and what contains the query is.
    let mut chars = name.chars();
    if !query.chars().all(|q| chars.any(|c| c.eq_ignore_ascii_case(&q))) {
        return None;
    }
    Some(if stdx::text::contains_ignore_case(name, query) { 4 } else { 8 })
}
