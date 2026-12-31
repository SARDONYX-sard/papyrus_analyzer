//! Loading the scripts a compilation needs.
//!
//! The import directories of a game hold thousands of scripts, and parsing
//! them all takes longer than compiling a mod. The loader only lists their
//! file names, then parses the scripts the targets need, transitively:
//!
//! - for the compiled scripts, every name they mention (types, `extends`,
//!   `Import`, and identifiers, which may be scripts used as receivers);
//! - for the scripts they use, the names of their declarations (`extends`,
//!   `Import`, the types of properties, variables, parameters and results),
//!   which is all name resolution and type checking look at.
//!
//! The other scripts are registered with their name only: the compiler checks
//! that variables are not named like any known script.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use papyrus_ide::{
    DiskDoc, Origin, ScriptIndex, Workspace,
    index::{BaseType, TypeRef},
};
use papyrus_intern::Name;
use papyrus_parser::{
    SyntaxKind, SyntaxNode,
    ast::{self, AstNode},
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use stdx::num::to_u16;

use crate::log;

/// Where imported scripts are.
#[derive(Clone)]
pub enum Import<'a> {
    /// The `.psc` files below a directory. They are listed once per process.
    Dir(PathBuf),
    /// Scripts that need not be on disk.
    Scripts(&'a dyn ScriptSource),
}

/// Imported scripts made on demand: decompiled from an archive of the game,
/// downloaded... Thousands of names cost little, as [`ScriptSource::text`] is
/// only asked for the scripts a compilation needs.
pub trait ScriptSource {
    /// The names of the scripts, without `.psc`. Of names that only differ by
    /// case, the first counts.
    fn names(&self) -> Vec<String>;

    /// The source of the script `name`, spelled as in [`ScriptSource::names`],
    /// asked at most once per compilation; `None`: it cannot be read, and is
    /// then an unknown script.
    fn text(&self, name: &str) -> Option<String>;
}

/// Adds `targets` and the scripts of `imports` they need to `ws`.
pub fn load(ws: &mut Workspace, targets: &[PathBuf], imports: &[PathBuf]) {
    // Read and parsed on all cores.
    let docs: Vec<(PathBuf, DiskDoc, ScriptIndex)> = targets
        .par_iter()
        .filter_map(|path| {
            let (text, modified) = papyrus_ide::read_file_with_time(path)?;
            let (doc, index) = DiskDoc::new(Arc::from(text), modified);
            Some((path.clone(), doc, index))
        })
        .collect();
    load_docs(ws, docs, &dirs(imports));
}

/// Like [`load`], with the text of the targets, which need not be on disk: the
/// examples of doc tests.
pub fn load_texts(ws: &mut Workspace, targets: &[(PathBuf, String)], imports: &[PathBuf]) {
    load_from(ws, targets, &dirs(imports));
}

fn dirs(imports: &[PathBuf]) -> Vec<Import<'static>> {
    imports.iter().cloned().map(Import::Dir).collect()
}

/// Like [`load_texts`], with imports of any kind.
pub(crate) fn load_from(ws: &mut Workspace, targets: &[(PathBuf, String)], imports: &[Import<'_>]) {
    let docs = targets
        .par_iter()
        .map(|(path, text)| {
            let (doc, index) = DiskDoc::new(Arc::from(text.as_str()), None);
            (path.clone(), doc, index)
        })
        .collect();
    load_docs(ws, docs, imports);
}

/// Adds the parsed targets, kept parsed for their compilation, and the
/// scripts of `imports` they need.
fn load_docs(
    ws: &mut Workspace,
    targets: Vec<(PathBuf, DiskDoc, ScriptIndex)>,
    imports: &[Import<'_>],
) {
    let start = std::time::Instant::now();
    // Script name (its file name, which `Name` compares ignoring case) to
    // file, the first import directory winning.
    let mut files: FxHashMap<Name, Imported<'_>> = FxHashMap::default();
    for (i, import) in imports.iter().enumerate() {
        let origin = Origin::Import(to_u16(i));
        match import {
            Import::Dir(dir) => {
                let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.clone());
                for path in scripts_of(&dir) {
                    let Some(stem) = path.file_stem() else { continue };
                    let name = Name::new(&stem.to_string_lossy());
                    files.entry(name).or_insert(Imported { path, origin, source: None });
                }
            }
            Import::Scripts(source) => {
                for name in source.names() {
                    files.entry(Name::new(&name)).or_insert_with(|| Imported {
                        // Not a path of the disk, but one per script.
                        path: PathBuf::from(format!("<import {i}>/{name}.psc")),
                        origin,
                        source: Some((*source, name)),
                    });
                }
            }
        }
    }
    log::info!("{} scripts in the imports", files.len());

    let mut loaded: FxHashSet<Name> = FxHashSet::default();
    let mut queue: Vec<Name> = Vec::new();
    for (path, doc, index) in targets {
        loaded.extend(index.name);
        mentioned_names(doc.tree.root(&doc.text), &mut queue);
        declared_names(&index, &mut queue);
        ws.set_disk_doc(path, doc, index, Origin::Workspace);
    }

    let mut parsed = 0_usize;
    while let Some(name) = queue.pop() {
        if !loaded.insert(name) {
            continue;
        }
        let Some(Imported { path, origin, source }) = files.get(&name) else { continue };
        let text = match source {
            Some((source, name)) => source.text(name),
            None => papyrus_ide::read_file(path),
        };
        let Some(text) = text else { continue };
        let index = papyrus_ide::index_text(&text);
        declared_names(&index, &mut queue);
        ws.set_disk_index(path.clone(), index, *origin);
        parsed = parsed.saturating_add(1);
    }

    // The rest by name only; not the ones a previous load parsed.
    let mut stubs = 0_usize;
    for (&name, Imported { path, origin, .. }) in &files {
        if loaded.contains(&name) || ws.file_id(path).is_some() {
            continue;
        }
        let index = ScriptIndex { name: Some(name), ..ScriptIndex::default() };
        ws.set_disk_index(path.clone(), index, *origin);
        stubs = stubs.saturating_add(1);
    }
    log::info!("parsed {parsed} scripts, {stubs} by name only, in {:?}", start.elapsed());
}

/// An imported script, not read yet.
struct Imported<'a> {
    path: PathBuf,
    origin: Origin,
    /// What has it, with its name there; `None`: the file `path`.
    source: Option<(&'a dyn ScriptSource, String)>,
}

/// Every name the source mentions that could be a script.
fn mentioned_names(root: SyntaxNode<'_>, out: &mut Vec<Name>) {
    for node in root.descendants() {
        let name = match node.kind() {
            SyntaxKind::NAME_REF => ast::NameRef::cast(node).map(|n| n.text()),
            SyntaxKind::TYPE => {
                ast::Type::cast(node).filter(|t| !t.is_primitive()).map(|t| t.base_text())
            }
            _ => None,
        };
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            out.push(Name::new(name));
        }
    }
}

/// The scripts the declarations of a script refer to.
fn declared_names(index: &ScriptIndex, out: &mut Vec<Name>) {
    let mut push = |ty: Option<TypeRef>| {
        if let Some(TypeRef { base: BaseType::Object(name), .. }) = ty {
            out.push(name);
        }
    };
    for m in index.members.iter() {
        push(m.ty);
        for p in m.params.iter() {
            push(p.ty);
        }
    }
    out.extend(index.extends.iter().chain(index.imports.iter()).copied());
}

/// The `.psc` files below the import directory `dir`, listed once per process:
/// the game scripts do not change while a command runs, and a run of tests loads
/// scripts many times.
fn scripts_of(dir: &Path) -> Vec<PathBuf> {
    use std::sync::{Mutex, OnceLock};
    static LISTED: OnceLock<Mutex<FxHashMap<PathBuf, Vec<PathBuf>>>> = OnceLock::new();
    let listed = LISTED.get_or_init(Default::default);
    if let Some(found) = listed.lock().ok().and_then(|l| l.get(dir).cloned()) {
        return found;
    }
    let mut found = Vec::new();
    list_scripts(dir, &mut found);
    if let Ok(mut l) = listed.lock() {
        l.insert(dir.to_path_buf(), found.clone());
    }
    found
}

/// The `.psc` files below `dir`.
fn list_scripts(dir: &Path, out: &mut Vec<PathBuf>) {
    // The type comes with the entry: no `stat` per file, which matters with
    // thousands of scripts.
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(PathBuf, bool)> =
        entries.flatten().map(|e| (e.path(), e.file_type().is_ok_and(|t| t.is_dir()))).collect();
    entries.sort();
    for (path, is_dir) in entries {
        if is_dir {
            list_scripts(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("psc")) {
            out.push(path);
        }
    }
}
