//! Compiler of Papyrus scripts (Skyrim) to `.pex` files.
//!
//! The public API is small: [`CompileRequest`] compiles scripts from memory to
//! memory, [`compile`] a script of a workspace that [`loader`] filled, and
//! [`cli`] is the command line of `PapyrusCompiler.exe`. Inside, a script goes
//! through:
//!
//! 1. the front end of the language server ([`papyrus_ide`]): parsed,
//!    checked ([`papyrus_ide::diagnostics`]), lowered to HIR and type
//!    checked;
//! 2. `codegen`: each function body to instructions with labels and named
//!    operands (`codegen::ir`), following the conventions of the official
//!    compiler, then the optional optimizations (`codegen::opt`);
//! 3. `assemble`: the declarations and the bodies to a `.pex` file: labels to
//!    jump offsets, names to the string table, and the debug line numbers.
//!
//! ```text
//! src/
//!   lib.rs        compile(): the steps above, for one script
//!   request.rs    CompileRequest: scripts from memory to memory
//!   loader.rs     the scripts a compilation needs, in a workspace
//!   codegen/      a function body to instructions
//!   assemble/     a script to a .pex file
//!   cli/          the command line
//!   log.rs        progress logs (`-log`)
//! ```

mod assemble;
pub mod cli;
mod codegen;
pub mod loader;
mod log;
mod request;

use papyrus_ide::{Diagnostic, FileId, Severity, Workspace, sema::FileSource};
use papyrus_pex::PexFile;
use stdx::num::to_i64;

pub use request::{
    CompileRequest, CompiledScript, Import, ScriptError, ScriptErrors, ScriptSource, SourceFile,
};

/// Options of [`compile`].
#[derive(Clone, Debug)]
pub struct CompileOptions {
    /// Run the optimization passes (like `-optimize` of the official
    /// compiler).
    pub optimize: bool,
    /// Write line numbers, needed for script errors in the game logs.
    pub debug_info: bool,
    /// What the header says about the compilation, see [`PexHeader`].
    pub header: PexHeader,
}

impl Default for CompileOptions {
    fn default() -> Self {
        CompileOptions { optimize: false, debug_info: true, header: PexHeader::default() }
    }
}

/// The fields of the `.pex` header that depend on the machine and the time,
/// as the official compiler writes them. Set, they make builds reproducible
/// or hide the user and machine names; `None` keeps the default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PexHeader {
    /// The user name; default: `USERNAME` (or `USER`).
    pub user: Option<String>,
    /// The machine name; default: `COMPUTERNAME` (or `HOSTNAME`).
    pub computer: Option<String>,
    /// The compilation time, in seconds since 1970; default: now.
    pub time: Option<i64>,
    /// The modification time of the source in the debug info, in seconds
    /// since 1970; default: the one of the file.
    pub source_time: Option<i64>,
}

impl PexHeader {
    /// No names and no times: the same sources make the same files, and nothing
    /// tells who compiled them.
    pub fn reproducible() -> PexHeader {
        PexHeader {
            user: Some(String::new()),
            computer: Some(String::new()),
            time: Some(0),
            source_time: Some(0),
        }
    }
}

/// Why a script did not compile.
#[derive(Clone, Debug)]
pub enum CompileError {
    /// The source could not be read.
    Unreadable,
    /// The script has errors.
    Diagnostics(Vec<Diagnostic>),
}

/// Compiles `file` of the workspace. The scripts it uses (parents, imports,
/// types) must be known to the workspace.
pub fn compile(
    ws: &Workspace,
    file: FileId,
    options: &CompileOptions,
) -> Result<PexFile<'static>, CompileError> {
    let path = &ws.file(file).path;
    let start = std::time::Instant::now();
    log::info!("checking {}", path.display());
    // Read, parsed, lowered and type checked once, for the checks and the
    // code.
    let (source, syntax_errors) =
        FileSource::load_with_errors(ws, file).ok_or(CompileError::Unreadable)?;
    let (diagnostics, bodies) =
        papyrus_ide::diagnostics_with_bodies(ws, file, &source, &syntax_errors);
    let errors: Vec<Diagnostic> =
        diagnostics.into_iter().filter(|d| d.severity == Severity::Error).collect();
    if !errors.is_empty() {
        log::info!("{} errors in {}", errors.len(), path.display());
        return Err(CompileError::Diagnostics(errors));
    }
    log::debug!("checked in {:?}", start.elapsed());
    let sema = source.sema(ws, file);
    let info = assemble::SourceInfo {
        file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        modified: options.header.source_time.unwrap_or_else(|| {
            ws.modified(file)
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| to_i64(d.as_secs()))
        }),
    };
    let pex = assemble::assemble(sema, bodies, &info, options);
    log::info!(
        "compiled {} in {:?} ({} strings)",
        sema.index.name_str(),
        start.elapsed(),
        pex.string_table.len()
    );
    Ok(pex)
}

#[cfg(test)]
mod tests;
