//! Which functions override a function of a parent script, and which are
//! overridden by child scripts.
//!
//! Papyrus has no `override` keyword: a function or event declared with the
//! name of one of a parent script replaces it. The editor shows it:
//!
//! - an inlay hint `overrides Quest` after the declaration, or `event of
//!   Form` for the events the game sends (native events of the engine
//!   scripts);
//! - a code lens `overridden in N scripts` above functions children
//!   replace;
//! - a line in the hover.

use papyrus_intern::Name;
use papyrus_parser::{SyntaxKind, SyntaxNode, TextRange, TextSize};
use rustc_hash::FxHashMap;
use stdx::num::to_u32;

use super::{def_location, navigation::NavTarget, with_sema};
use crate::{
    FileId, Origin, Workspace,
    index::{Flags, Member, MemberKind},
    sema::{Def, Sema},
};

/// What a declaration replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverrideKind {
    /// A function or event of a parent script.
    Override,
    /// An event the game sends, declared `Native` by an engine script.
    EngineEvent,
}

/// A function or event replacing one of a parent script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
    /// The name of the declaration in the current file.
    pub name_range: TextRange,
    /// Where the hint goes: the end of the declaration line.
    pub hint_offset: TextSize,
    /// The script declaring the replaced function.
    pub base_script: Name,
    /// The replaced function.
    pub base: NavTarget,
    /// What is replaced.
    pub kind: OverrideKind,
}

/// A function or event that child scripts replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overridden {
    /// The name of the declaration in the current file.
    pub name_range: TextRange,
    /// The replacing declarations.
    pub by: Vec<NavTarget>,
}

/// A function or event outside of states (states replace functions of the
/// same script, which is not an override of a parent).
pub(crate) fn is_overridable(m: &Member) -> bool {
    m.is_callable() && m.property.is_none() && m.state.is_none()
}

/// The functions and events of `file` that override a parent script.
pub fn overrides(ws: &Workspace, file: FileId) -> Vec<Override> {
    with_sema(ws, file, |sema| {
        let Some(script) = sema.script_name() else { return Vec::new() };
        let mut out = Vec::new();
        for m in sema.index.members.iter().filter(|m| is_overridable(m)) {
            let Some((base_script, base, kind)) = base_of(sema, script, m.name) else { continue };
            let hint_offset = header_end(sema, m.name_range).unwrap_or(m.name_range.end());
            out.push(Override { name_range: m.name_range, hint_offset, base_script, base, kind });
        }
        out
    })
    .unwrap_or_default()
}

/// The nearest function `name` up the `extends` chain of `script`.
fn base_of(sema: &Sema<'_>, script: Name, name: Name) -> Option<(Name, NavTarget, OverrideKind)> {
    sema.chain(script).skip(1).find_map(|(file, index)| {
        let mut members = index.members.iter().enumerate();
        let (i, m) = members.find(|(_, m)| is_overridable(m) && m.name == name)?;
        let kind = if m.kind == MemberKind::Event && m.flags.contains(Flags::NATIVE) {
            OverrideKind::EngineEvent
        } else {
            OverrideKind::Override
        };
        let (target, focus_range, full_range) =
            def_location(sema, Def::Member { file, index: to_u32(i) })?;
        Some((index.name?, NavTarget { file: target, focus_range, full_range }, kind))
    })
}

/// The end of the first line of the declaration whose name is at `name`.
fn header_end(sema: &Sema<'_>, name: TextRange) -> Option<TextSize> {
    let tok = sema.root.token_at_offset(name.start()).right_biased()?;
    let decl: SyntaxNode<'_> = tok
        .parent()?
        .ancestors()
        .find(|n| matches!(n.kind(), SyntaxKind::FUNCTION | SyntaxKind::EVENT))?;
    let mut end = None;
    let mut cur = decl.first_token();
    while let Some(t) = cur {
        if t.kind() == SyntaxKind::NEWLINE || t.text_range().start() >= decl.text_range().end() {
            break;
        }
        if !t.kind().is_trivia() {
            end = Some(t.text_range().end());
        }
        cur = t.next_token();
    }
    end
}

/// The functions and events of `file` that child scripts override, with the
/// overriding declarations.
pub fn overridden(ws: &Workspace, file: FileId) -> Vec<Overridden> {
    let index = &ws.file(file).index;
    let Some(script) = index.name else { return Vec::new() };
    let overridable = || index.members.iter().filter(|m| is_overridable(m));
    let mut by_name: FxHashMap<Name, Vec<NavTarget>> =
        overridable().map(|m| (m.name, Vec::new())).collect();
    let all = ws.file(file).origin == Origin::Outside;
    for child in ws.extending(script) {
        let data = ws.file(child);
        if child == file || (data.origin == Origin::Outside && !all) {
            continue;
        }
        let child = super::navigation::NavFile::Script(child);
        for m in data.index.members.iter().filter(|m| is_overridable(m)) {
            // The first one, when the child declares it twice.
            if let Some(by) = by_name.get_mut(&m.name)
                && by.last().is_none_or(|last| last.file != child)
            {
                by.push(NavTarget {
                    file: child,
                    focus_range: m.name_range,
                    full_range: m.full_range,
                });
            }
        }
    }
    overridable()
        .filter_map(|m| {
            let by = by_name.get(&m.name).filter(|by| !by.is_empty())?.clone();
            Some(Overridden { name_range: m.name_range, by })
        })
        .collect()
}

/// The comment after the signature in hovers, like the inlay hints:
/// `overrides Base`, `event of Form`.
pub(crate) fn override_comment(sema: &Sema<'_>, def: Def) -> Option<String> {
    let Def::Member { file, index } = def else { return None };
    let m = sema.member(file, index);
    if !is_overridable(m) {
        return None;
    }
    let script = sema.ws.file(file).index.name?;
    let (base_script, _, kind) = base_of(sema, script, m.name)?;
    Some(match kind {
        OverrideKind::Override => format!("overrides {base_script}"),
        OverrideKind::EngineEvent => format!("event of {base_script}"),
    })
}
