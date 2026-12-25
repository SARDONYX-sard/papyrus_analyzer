//! The set of known script files.
//!
//! Every file has a [`ScriptIndex`]. Files opened in the editor additionally keep
//! their text and syntax tree, which are replaced on every edit. Closed files are
//! read back from disk on demand, e.g. to show the documentation of a function
//! declared in another script.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::SystemTime,
};

use papyrus_intern::{Name, Symbol};
use papyrus_parser::{SyntaxError, SyntaxTree};
use rustc_hash::{FxHashMap, FxHashSet};
use stdx::num::{to_u8, to_u16, to_u32, to_usize};

use crate::{LineIndex, ScriptIndex, flags::FlagTable};

/// Identifies a file of a [`Workspace`]. Ids are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// Where a file comes from, which decides which file wins when several files
/// declare the same script.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// A file of the opened workspace folders.
    Workspace,
    /// A file of the `n`-th configured import directory.
    Import(u16),
    /// A file of no project, next to a project: of a workspace folder without
    /// manifest, or outside of the sources of the manifest of its folder. It sees
    /// every script, like in limited mode, but projects do not see it.
    Outside,
    /// A script built into papyrus_analyzer (`PapyrusAnalyzer`, for tests):
    /// seen only by the files of the test directories
    /// ([`Workspace::set_test_dirs`]), and after every other script of the
    /// same name.
    Builtin,
}

/// The contents of a file opened in the editor.
#[derive(Clone, Debug)]
pub struct OpenDoc {
    /// The current text.
    pub text: Arc<str>,
    /// The editor version of the text.
    pub version: i32,
    /// The syntax tree of `text`.
    pub tree: Arc<SyntaxTree>,
    /// The syntax errors of `text`.
    pub errors: Arc<[SyntaxError]>,
    /// Line index of `text`.
    pub line_index: Arc<LineIndex>,
}

impl OpenDoc {
    /// Parses `text`.
    pub fn new(text: Arc<str>, version: i32) -> (OpenDoc, ScriptIndex) {
        let parse = papyrus_parser::parse(&text);
        let index = ScriptIndex::build(parse.source_file());
        let (tree, errors) = parse.into_parts();
        let line_index = Arc::new(LineIndex::new(&text));
        let doc =
            OpenDoc { text, version, tree: Arc::new(tree), errors: errors.into(), line_index };
        (doc, index)
    }
}

impl Origin {
    /// Whether the file is of the workspace folders, not of an import: it may be
    /// renamed in.
    pub fn is_own(self) -> bool {
        matches!(self, Origin::Workspace | Origin::Outside)
    }
}

/// A known file.
#[derive(Clone, Debug)]
pub struct FileData {
    /// Absolute path.
    pub path: PathBuf,
    /// Declarations of the file.
    pub index: Arc<ScriptIndex>,
    /// Editor contents, when open.
    pub open: Option<OpenDoc>,
    /// Where the file comes from.
    pub origin: Origin,
    /// The [`Scope`] the file belongs to, if any.
    scope: Option<u8>,
    /// The scopes seeing the file, as bits.
    visible_in: u64,
    /// The parse of the disk contents the index was built from, kept by
    /// [`Workspace::set_disk_doc`] for files about to be compiled.
    pub disk: Option<DiskDoc>,
}

/// The contents of a file read from disk, parsed: like [`OpenDoc`], for files
/// the compiler is about to check and compile, which then are not read nor
/// parsed again.
#[derive(Clone, Debug)]
pub struct DiskDoc {
    /// The text.
    pub text: Arc<str>,
    /// When the file was modified.
    pub modified: Option<SystemTime>,
    /// The syntax tree of `text`.
    pub tree: Arc<SyntaxTree>,
    /// The syntax errors of `text`.
    pub errors: Arc<[SyntaxError]>,
}

impl DiskDoc {
    /// Parses `text`.
    pub fn new(text: Arc<str>, modified: Option<SystemTime>) -> (DiskDoc, ScriptIndex) {
        let parse = papyrus_parser::parse(&text);
        let index = ScriptIndex::build(parse.source_file());
        let (tree, errors) = parse.into_parts();
        let doc = DiskDoc { text, modified, tree: Arc::new(tree), errors: errors.into() };
        (doc, index)
    }
}

/// A project of a multi-project workspace, for name resolution: like for the
/// compiler, its scripts see only the scripts below its `visible`
/// directories. A file belongs to the scope with the innermost source
/// directory containing it; files of no scope see every script.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// The source directories of the project.
    pub sources: Vec<PathBuf>,
    /// The directories its scripts see: its sources, the sources of its
    /// dependencies and its imports.
    pub visible: Vec<PathBuf>,
    /// Its flags file; `None` for the one of [`Workspace::flags`].
    pub flags: Option<PathBuf>,
}

/// [`Scope`] directories as [`path_key`]s ending with `/`.
#[derive(Clone, Debug, Default)]
struct ScopeKeys {
    sources: Vec<String>,
    visible: Vec<String>,
    /// The index of its flags file in [`Workspace::flag_tables`].
    flags: u16,
}

/// At most this many scopes restrict name resolution; files of the others
/// see every script.
const MAX_SCOPES: usize = 64;

/// All known files. Cheap to clone: what does not change is shared.
#[derive(Clone, Debug)]
pub struct Workspace {
    files: Vec<Option<Arc<FileData>>>,
    by_path: Arc<FxHashMap<String, FileId>>,
    by_script: Arc<FxHashMap<Symbol, Vec<FileId>>>,
    /// The files extending each script, directly.
    by_parent: Arc<FxHashMap<Symbol, Vec<FileId>>>,
    /// The flags files: the first for the scripts of no scope with its own, then
    /// those of the scopes.
    flag_tables: Vec<FlagTable>,
    scopes: Vec<ScopeKeys>,
    /// The test directories, as [`path_key`]s ending with `/`.
    test_dirs: Vec<String>,
}

impl Default for Workspace {
    fn default() -> Workspace {
        Workspace {
            files: Vec::new(),
            by_path: Arc::default(),
            by_script: Arc::default(),
            by_parent: Arc::default(),
            flag_tables: vec![FlagTable::default()],
            scopes: Vec::new(),
            test_dirs: Vec::new(),
        }
    }
}

/// Normalizes a path into a lookup key. Windows paths are case-insensitive.
fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.is_ascii() {
        // Most paths: one allocation.
        let mut key = String::with_capacity(s.len());
        key.extend(s.chars().map(|c| match c {
            '\\' => '/',
            c if cfg!(windows) => c.to_ascii_lowercase(),
            c => c,
        }));
        return key;
    }
    let s = s.replace('\\', "/");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// The [`path_key`] of a directory, ending with `/`.
fn dir_key(dir: &Path) -> String {
    let mut k = path_key(dir);
    if !k.ends_with('/') {
        k.push('/');
    }
    k
}

/// Moves `id` from the files of the script `old` to the ones of `new`.
fn update(
    files: &mut Arc<FxHashMap<Symbol, Vec<FileId>>>,
    id: FileId,
    old: Option<Name>,
    new: Option<Name>,
) {
    let (old, new) = (old.map(Name::key), new.map(Name::key));
    if old == new {
        // Most edits: the table stays shared with the copies of the workspace.
        return;
    }
    let files = Arc::make_mut(files);
    if let Some(ids) = old.and_then(|old| files.get_mut(&old)) {
        ids.retain(|&i| i != id);
    }
    if let Some(new) = new {
        files.entry(new).or_default().push(id);
    }
}

impl Workspace {
    /// Creates an empty workspace.
    pub fn new() -> Workspace {
        Workspace::default()
    }

    /// Looks a file up by path.
    pub fn file_id(&self, path: &Path) -> Option<FileId> {
        self.by_path.get(&path_key(path)).copied()
    }

    /// The data of a file.
    ///
    /// An id is of use as long as its file is known: a removed file is an empty one,
    /// without path.
    pub fn file(&self, id: FileId) -> &FileData {
        static REMOVED: LazyLock<FileData> = LazyLock::new(|| FileData {
            path: PathBuf::new(),
            index: Arc::default(),
            open: None,
            origin: Origin::Outside,
            scope: None,
            visible_in: 0,
            disk: None,
        });
        self.files.get(to_usize(id.0)).and_then(Option::as_deref).unwrap_or(&REMOVED)
    }

    /// `None` if the file was removed.
    fn file_mut(&mut self, id: FileId) -> Option<&mut FileData> {
        self.files.get_mut(to_usize(id.0))?.as_mut().map(Arc::make_mut)
    }

    /// Iterates over all files.
    pub fn files(&self) -> impl Iterator<Item = (FileId, &FileData)> {
        self.files
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.as_deref().map(|f| (FileId(to_u32(i)), f)))
    }

    /// Iterates over the files opened in the editor.
    pub fn open_files(&self) -> impl Iterator<Item = (FileId, &FileData)> {
        self.files().filter(|(_, f)| f.open.is_some())
    }

    /// The files `from` may know: the others do not see [`Origin::Outside`] ones.
    pub fn files_from(&self, from: FileId) -> impl Iterator<Item = (FileId, &FileData)> {
        let all = self.file(from).origin == Origin::Outside;
        self.files().filter(move |(_, f)| all || f.origin != Origin::Outside)
    }

    /// Sets where a file comes from, e.g. of a file opened before being indexed.
    pub fn set_origin(&mut self, id: FileId, origin: Origin) {
        if let Some(file) = self.file_mut(id) {
            file.origin = origin;
        }
    }

    /// Number of known files.
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    /// Adds or replaces the index of a file read from disk. Editor contents of
    /// an open file take precedence and are kept.
    pub fn set_disk_index(&mut self, path: PathBuf, index: ScriptIndex, origin: Origin) -> FileId {
        match self.file_id(&path) {
            Some(id) => {
                let Some(file) = self.file_mut(id) else { return id };
                file.origin = file.origin.min(origin);
                // The file changed on disk: a kept text is stale.
                file.disk = None;
                if file.open.is_none() {
                    let old = std::mem::replace(&mut file.index, Arc::new(index));
                    self.reindex_script(id, &old);
                }
                id
            }
            None => self.insert(FileData {
                path,
                index: Arc::new(index),
                open: None,
                origin,
                scope: None,
                visible_in: 0,
                disk: None,
            }),
        }
    }

    /// Like [`Workspace::set_disk_index`], keeping the parsed contents the
    /// index was built from: [`Workspace::text`], [`Workspace::modified`] and
    /// `FileSource::load` then do not go to the disk nor parse again. For files
    /// about to be compiled.
    pub fn set_disk_doc(
        &mut self,
        path: PathBuf,
        doc: DiskDoc,
        index: ScriptIndex,
        origin: Origin,
    ) -> FileId {
        let id = self.set_disk_index(path, index, origin);
        if let Some(file) = self.file_mut(id) {
            file.disk = Some(doc);
        }
        id
    }

    /// Sets the editor contents of a file, adding the file if needed.
    pub fn set_open(&mut self, path: PathBuf, text: Arc<str>, version: i32) -> FileId {
        let (doc, index) = OpenDoc::new(text, version);
        match self.file_id(&path) {
            Some(id) => {
                let Some(file) = self.file_mut(id) else { return id };
                file.open = Some(doc);
                let old = std::mem::replace(&mut file.index, Arc::new(index));
                self.reindex_script(id, &old);
                id
            }
            None => self.insert(FileData {
                path,
                index: Arc::new(index),
                open: Some(doc),
                origin: Origin::Workspace,
                scope: None,
                visible_in: 0,
                disk: None,
            }),
        }
    }

    /// Drops the editor contents of a file and re-reads it from disk. The file is
    /// forgotten when it does not exist on disk anymore.
    pub fn close(&mut self, id: FileId) {
        let path = self.file(id).path.clone();
        match crate::read_file(&path) {
            Some(text) => {
                let index = crate::index_text(&text);
                let Some(file) = self.file_mut(id) else { return };
                file.open = None;
                file.disk = None;
                let old = std::mem::replace(&mut file.index, Arc::new(index));
                self.reindex_script(id, &old);
            }
            None => self.remove(id),
        }
    }

    /// Undoes the changes of the file `id`, the only one changed since `self` was
    /// cloned from `original`: much cheaper than another clone.
    pub fn restore(&mut self, id: FileId, original: &Workspace) {
        let script = |ws: &Workspace| {
            let index = &ws.file(id).index;
            (index.name.map(Name::key), index.extends.map(Name::key))
        };
        let same_script = script(self) == script(original);
        let i = to_usize(id.0);
        match (self.files.get_mut(i), original.files.get(i)) {
            (Some(file), Some(old)) if old.is_some() && same_script => file.clone_from(old),
            _ => self.clone_from(original),
        }
    }

    /// Forgets a file.
    pub fn remove(&mut self, id: FileId) {
        let Some(file) = self.files.get_mut(to_usize(id.0)).and_then(Option::take) else { return };
        Arc::make_mut(&mut self.by_path).remove(&path_key(&file.path));
        update(&mut self.by_script, id, file.index.name, None);
        update(&mut self.by_parent, id, file.index.extends, None);
    }

    /// Sets the projects of a multi-project workspace; empty for one project,
    /// whose scripts see every script.
    pub fn set_scopes(&mut self, scopes: &[Scope]) {
        // Open flags files keep the text of the editor.
        let old = std::mem::take(&mut self.flag_tables);
        let mut old = old.into_iter();
        self.flag_tables = vec![old.next().unwrap_or_default()];
        let old: Vec<FlagTable> = old.collect();
        self.scopes = scopes
            .iter()
            .map(|s| ScopeKeys {
                sources: s.sources.iter().map(|d| dir_key(d)).collect(),
                visible: s.visible.iter().map(|d| dir_key(d)).collect(),
                flags: s.flags.as_ref().map_or(0, |path| self.scope_flag_table(path, &old)),
            })
            .collect();
        let scopings: Vec<_> =
            self.files.iter().map(|f| f.as_ref().map(|f| self.scoping(&f.path))).collect();
        for (file, scoping) in self.files.iter_mut().zip(scopings) {
            if let (Some(file), Some(scoping)) = (file, scoping)
                && (file.scope, file.visible_in) != scoping
            {
                let file = Arc::make_mut(file);
                (file.scope, file.visible_in) = scoping;
            }
        }
    }

    /// The index of the table of the flags file `path`, kept from `old` or read.
    /// Scopes sharing a file share a table, so that their flags are the same.
    fn scope_flag_table(&mut self, path: &Path, old: &[FlagTable]) -> u16 {
        let same =
            |t: &&FlagTable| t.path.as_deref().is_some_and(|p| path_key(p) == path_key(path));
        if let Some(i) = self.flag_tables.iter().position(|t| same(&t)) {
            return to_u16(i);
        }
        let table = match old.iter().find(same) {
            Some(table) => table.clone(),
            None => match crate::read_file(path) {
                Some(text) => FlagTable::parse(Some(path.to_path_buf()), Arc::from(text)),
                // Reported on the manifest.
                None => return 0,
            },
        };
        let i = to_u16(self.flag_tables.len());
        self.flag_tables.push(table);
        i
    }

    /// Sets the test directories, whose files see the [`Origin::Builtin`]
    /// scripts.
    pub fn set_test_dirs(&mut self, dirs: &[PathBuf]) {
        self.test_dirs = dirs.iter().map(|d| dir_key(d)).collect();
    }

    /// Whether `file` is below a test directory.
    pub fn is_test_file(&self, file: FileId) -> bool {
        let key = path_key(&self.file(file).path);
        self.test_dirs.iter().any(|d| key.starts_with(d.as_str()))
    }

    /// Whether the script of `target` may be used by `from`: built-in
    /// scripts only by test files.
    pub fn is_visible(&self, target: FileId, from: FileId) -> bool {
        self.file(target).origin != Origin::Builtin || self.is_test_file(from)
    }

    /// The scope of a file and the scopes seeing it.
    fn scoping(&self, path: &Path) -> (Option<u8>, u64) {
        if self.scopes.is_empty() {
            return (None, 0);
        }
        let key = path_key(path);
        let scopes = self.scopes.iter().take(MAX_SCOPES).enumerate();
        let scope = scopes
            .clone()
            .filter_map(|(i, s)| {
                let depth = s
                    .sources
                    .iter()
                    .filter(|d| key.starts_with(d.as_str()))
                    .map(String::len)
                    .max()?;
                Some((depth, to_u8(i)))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, i)| i);
        let visible_in = scopes
            .filter(|(_, s)| s.visible.iter().any(|d| key.starts_with(d.as_str())))
            .fold(0, |bits, (i, _)| bits | 1 << i);
        (scope, visible_in)
    }

    fn insert(&mut self, mut data: FileData) -> FileId {
        (data.scope, data.visible_in) = self.scoping(&data.path);
        let id = FileId(to_u32(self.files.len()));
        Arc::make_mut(&mut self.by_path).insert(path_key(&data.path), id);
        update(&mut self.by_script, id, None, data.index.name);
        update(&mut self.by_parent, id, None, data.index.extends);
        self.files.push(Some(Arc::new(data)));
        id
    }

    /// After the change of the index `old` of the file `id`.
    fn reindex_script(&mut self, id: FileId, old: &ScriptIndex) {
        let (name, extends) = (self.file(id).index.name, self.file(id).index.extends);
        update(&mut self.by_script, id, old.name, name);
        update(&mut self.by_parent, id, old.extends, extends);
    }

    /// The files whose script extends `script`, directly or not, in the order of
    /// [`Workspace::files`].
    pub fn extending(&self, script: Name) -> Vec<FileId> {
        let mut out = Vec::new();
        // The scripts whose children are looked for, once each: `extends` may be a
        // cycle.
        let mut parents = vec![script.key()];
        let mut seen: FxHashSet<Symbol> = parents.iter().copied().collect();
        while let Some(parent) = parents.pop() {
            for &id in self.by_parent.get(&parent).into_iter().flatten() {
                out.push(id);
                // Of the files declaring a script, the others are not the parent
                // of any.
                if let Some(name) = self.file(id).index.name
                    && self.script(name) == Some(id)
                    && seen.insert(name.key())
                {
                    parents.push(name.key());
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// The files of `script` and of every script that may extend it, directly or
    /// not, in the order of [`Workspace::files`].
    ///
    /// Which file declares a parent depends on the file asking
    /// ([`Workspace::script_near`]): here any file declaring it counts, for the
    /// caller to follow the `extends` chains of these few only.
    pub fn maybe_extending(&self, script: Name) -> Vec<FileId> {
        let mut out = Vec::new();
        let mut names = vec![script];
        let mut seen: FxHashSet<Symbol> = FxHashSet::from_iter([script.key()]);
        while let Some(name) = names.pop() {
            out.extend(self.script(name));
            let children = self.by_parent.get(&name.key()).into_iter().flatten();
            names.extend(
                children
                    .filter_map(|&id| self.file(id).index.name)
                    .filter(|child| seen.insert(child.key())),
            );
        }
        out.sort_unstable();
        out
    }

    /// The file declaring script `name`.
    ///
    /// When several files declare the same script, open files win, then files
    /// whose name matches the script name, then the origin order.
    pub fn script(&self, name: Name) -> Option<FileId> {
        self.pick_script(name, None)
    }

    /// Like [`Workspace::script`], as seen from file `near`: a file always sees
    /// itself under its own script name, and among duplicates the file sharing
    /// the longest directory prefix with `near` wins after open files and origin.
    pub fn script_near(&self, name: Name, near: FileId) -> Option<FileId> {
        if self.file(near).index.name == Some(name) {
            return Some(near);
        }
        self.pick_script(name, Some(near))
    }

    fn pick_script(&self, name: Name, near: Option<FileId>) -> Option<FileId> {
        let ids = self.by_script.get(&name.key())?;
        // A file of a scope sees only the scripts visible from its scope.
        let scope = near.and_then(|n| self.file(n).scope);
        let visible = |id: FileId| {
            // Built-in scripts are in no directory: `is_visible` tells.
            let in_scope = self.file(id).origin == Origin::Builtin
                || scope.is_none_or(|s| self.file(id).visible_in & 1 << s != 0);
            in_scope && near.is_none_or(|n| self.is_visible(id, n))
        };
        if let [only] = ids.as_slice() {
            return Some(*only).filter(|&id| visible(id));
        }
        let near_dir = near.and_then(|n| self.file(n).path.parent().map(Path::to_path_buf));
        // Scripts of no project have no imports: the nearest one wins.
        let any_origin = near.is_some_and(|n| self.file(n).origin == Origin::Outside);
        ids.iter().copied().filter(|&id| visible(id)).min_by_key(|&id| {
            let f = self.file(id);
            let stem_matches = f
                .path
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name.as_str()));
            let shared = near_dir.as_deref().map_or(0, |dir| {
                dir.components().zip(f.path.components()).take_while(|(a, b)| a == b).count()
            });
            let origin = if any_origin { Origin::Workspace } else { f.origin };
            (f.open.is_none(), !stem_matches, origin, std::cmp::Reverse(shared), id)
        })
    }

    /// All files declaring script `name`.
    pub fn scripts_named(&self, name: Name) -> &[FileId] {
        self.by_script.get(&name.key()).map_or(&[], |v| v)
    }

    /// Iterates over every distinct script name of the projects, with its best
    /// file.
    pub fn all_scripts(&self) -> impl Iterator<Item = (Name, FileId)> + '_ {
        self.every_script().filter(|&(_, id)| self.file(id).origin != Origin::Outside)
    }

    /// Like [`Workspace::all_scripts`], for what `from` may know: everything for a
    /// script of no project.
    pub fn all_scripts_from(&self, from: FileId) -> impl Iterator<Item = (Name, FileId)> + '_ {
        let all = self.file(from).origin == Origin::Outside;
        self.every_script().filter(move |&(_, id)| all || self.file(id).origin != Origin::Outside)
    }

    fn every_script(&self) -> impl Iterator<Item = (Name, FileId)> + '_ {
        self.by_script.keys().filter_map(|&key| {
            let name = Name::new(key.as_str());
            let id = self.script(name)?;
            Some((self.file(id).index.name.unwrap_or(name), id))
        })
    }

    /// The user flags (`Hidden`, `Conditional`, ...) of the scripts of no scope
    /// with a flags file.
    pub fn flags(&self) -> &FlagTable {
        self.flag_table(0)
    }

    /// The flags seen by the script of `file`.
    pub fn flags_of(&self, file: FileId) -> &FlagTable {
        self.flag_table(self.flag_table_of(file))
    }

    /// The index of the flags seen by the script of `file`.
    pub fn flag_table_of(&self, file: FileId) -> u16 {
        let scope = self.file(file).scope;
        scope.and_then(|s| self.scopes.get(to_usize(s))).map_or(0, |s| s.flags)
    }

    /// The flags of an index of [`Workspace::flag_table_of`].
    pub fn flag_table(&self, table: u16) -> &FlagTable {
        static NONE: LazyLock<FlagTable> = LazyLock::new(FlagTable::default);
        self.flag_tables.get(to_usize(table)).or(self.flag_tables.first()).unwrap_or(&NONE)
    }

    /// Every flags file in use.
    pub fn flag_tables(&self) -> impl Iterator<Item = (u16, &FlagTable)> {
        self.flag_tables.iter().enumerate().map(|(i, t)| (to_u16(i), t))
    }

    /// The index of the flags of the file `path`.
    pub fn flag_table_at(&self, path: &Path) -> Option<u16> {
        let same = |t: &FlagTable| t.path.as_deref().is_some_and(|p| path_key(p) == path_key(path));
        self.flag_tables.iter().position(same).map(to_u16)
    }

    /// Sets the flags file of the scripts of no scope with one, read from disk.
    /// Ignored while it is open in the editor, unless `path` is another file.
    pub fn set_flags_file(&mut self, path: PathBuf, text: Arc<str>) {
        let current = self.flags();
        if current.open && current.path.as_deref().is_some_and(|p| path_key(p) == path_key(&path)) {
            return;
        }
        self.set_flag_table(0, FlagTable::parse(Some(path), text));
    }

    /// Sets the editor contents of the flags file `path`: of the tables reading
    /// it, or the first one.
    pub fn set_flags_open(&mut self, path: PathBuf, text: Arc<str>) {
        let table = self.flag_table_at(&path).unwrap_or(0);
        self.set_flag_table(table, FlagTable { open: true, ..FlagTable::parse(Some(path), text) });
    }

    fn set_flag_table(&mut self, table: u16, flags: FlagTable) {
        if let Some(slot) = self.flag_tables.get_mut(to_usize(table)) {
            *slot = flags;
        }
    }

    /// The flags file `path` is closed or changed: re-reads it from disk.
    pub fn reload_flags(&mut self, path: &Path) {
        let Some(table) = self.flag_table_at(path) else { return };
        let flags = match crate::read_file(path) {
            Some(text) => FlagTable::parse(Some(path.to_path_buf()), Arc::from(text)),
            None => FlagTable::default(),
        };
        self.set_flag_table(table, flags);
    }

    /// Returns `true` if `path` is a flags file in use.
    pub fn is_flags_file(&self, path: &Path) -> bool {
        self.flag_table_at(path).is_some()
    }

    /// The text of a file: the editor contents, or the file read from disk.
    pub fn text(&self, id: FileId) -> Option<Arc<str>> {
        let file = self.file(id);
        match (&file.open, &file.disk) {
            (Some(doc), _) => Some(doc.text.clone()),
            (None, Some(doc)) => Some(doc.text.clone()),
            (None, None) => crate::read_file(&file.path).map(Arc::from),
        }
    }

    /// When the file was modified on disk: kept by [`Workspace::set_disk_doc`],
    /// else asked to the disk.
    pub fn modified(&self, id: FileId) -> Option<SystemTime> {
        let file = self.file(id);
        match &file.disk {
            Some(disk) => disk.modified,
            None => std::fs::metadata(&file.path).and_then(|m| m.modified()).ok(),
        }
    }
}
