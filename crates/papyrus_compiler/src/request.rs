//! Compiling scripts held in memory, for programs that embed the compiler:
//! nothing is printed, and only [`Import::Dir`] reads files.

use std::{fmt, path::PathBuf};

use papyrus_ide::{Diagnostic, TextSize, Workspace};
use papyrus_pex::PexFile;
use rayon::prelude::*;

pub use crate::loader::{Import, ScriptSource};
use crate::{CompileError, CompileOptions, loader};

/// The scripts to compile together, and what they need.
///
/// ```no_run
/// use papyrus_compiler::{CompileOptions, CompileRequest, Import, PexHeader, SourceFile};
///
/// let request = CompileRequest {
///     scripts: vec![SourceFile::new("Foo.psc", "ScriptName Foo extends Quest\n")],
///     imports: vec![Import::Dir("Data/Source/Scripts".into())],
///     flags: None,
///     options: CompileOptions { header: PexHeader::reproducible(), ..Default::default() },
/// };
/// for result in request.compile() {
///     match result {
///         Ok(script) => println!("{}: {:?}", script.name, script.pex.to_bytes()),
///         Err(errors) => eprintln!("{errors}"),
///     }
/// }
/// ```
#[derive(Default)]
pub struct CompileRequest<'a> {
    /// The scripts to compile. They see each other, before the imports.
    pub scripts: Vec<SourceFile>,
    /// Where the other scripts are, the first having priority.
    pub imports: Vec<Import<'a>>,
    /// The flags file (`TESV_Papyrus_Flags.flg`); `None`: the flags of Skyrim.
    pub flags: Option<SourceFile>,
    /// Compiler options.
    pub options: CompileOptions,
}

/// The text of a file, which need not be on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Its name is written in the `.pex`, and the errors show the path.
    pub path: PathBuf,
    /// Its text; [`papyrus_ide::decode_text`] decodes the bytes of a file.
    pub text: String,
}

impl SourceFile {
    /// A file of `path` with `text`.
    pub fn new(path: impl Into<PathBuf>, text: impl Into<String>) -> SourceFile {
        SourceFile { path: path.into(), text: text.into() }
    }
}

/// A script that compiled.
#[derive(Clone, Debug)]
pub struct CompiledScript {
    /// The name after `ScriptName`: the game wants the file `<name>.pex`.
    pub name: String,
    /// The compiled script; [`PexFile::to_bytes`] makes the file.
    pub pex: PexFile<'static>,
}

/// Why a script did not compile. Displayed as `PapyrusCompiler.exe` prints it:
/// a line `file(line,col): message` for each error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptErrors {
    /// The path of its [`SourceFile`].
    pub path: PathBuf,
    /// At least one.
    pub errors: Vec<ScriptError>,
}

/// An error in the source of a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    /// From 1.
    pub line: usize,
    /// In characters, from 1.
    pub column: usize,
    /// What is wrong.
    pub message: String,
}

impl ScriptError {
    pub(crate) fn new(text: &str, d: &Diagnostic) -> ScriptError {
        let (line, column) = position(text, d.range.start());
        ScriptError { line, column, message: d.message.clone() }
    }
}

impl fmt::Display for ScriptErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.errors.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{}({},{}): {}", self.path.display(), e.line, e.column, e.message)?;
        }
        Ok(())
    }
}

impl std::error::Error for ScriptErrors {}

impl CompileRequest<'_> {
    /// Compiles the scripts on all cores: a result for each one, in their order.
    pub fn compile(self) -> Vec<Result<CompiledScript, ScriptErrors>> {
        let mut ws = Workspace::new();
        if let Some(flags) = self.flags {
            ws.set_flags_file(flags.path, flags.text.into());
        }
        let (paths, texts): (Vec<_>, Vec<_>) =
            self.scripts.into_iter().map(|s| (s.path.clone(), (s.path, s.text))).unzip();
        loader::load_from(&mut ws, &texts, &self.imports);
        let (ws, options) = (&ws, &self.options);
        paths.into_par_iter().map(|path| compile_one(ws, path, options)).collect()
    }
}

fn compile_one(
    ws: &Workspace,
    path: PathBuf,
    options: &CompileOptions,
) -> Result<CompiledScript, ScriptErrors> {
    let file = ws.file_id(&path);
    let result = file.ok_or(CompileError::Unreadable).and_then(|file| {
        let name = ws.file(file).index.name_str().to_owned();
        crate::compile(ws, file, options).map(|pex| CompiledScript { name, pex })
    });
    result.map_err(|e| {
        let errors = match e {
            CompileError::Diagnostics(errors) => {
                let text = file.and_then(|file| ws.text(file)).unwrap_or_default();
                errors.iter().map(|d| ScriptError::new(&text, d)).collect()
            }
            CompileError::Unreadable => {
                vec![ScriptError { line: 1, column: 1, message: "cannot read the file".to_owned() }]
            }
        };
        ScriptErrors { path, errors }
    })
}

/// The line and the column of `offset`, from 1.
fn position(text: &str, offset: TextSize) -> (usize, usize) {
    let start = usize::from(offset).min(text.len());
    let before = &text[..text.floor_char_boundary(start)];
    let line = before.matches('\n').count().saturating_add(1);
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()).saturating_add(1);
    (line, column)
}
