//! `papyrus_analyzer cache`: the cache of the language server, see
//! [`crate::script_cache`].

#![allow(clippy::print_stdout, clippy::print_stderr)]

use crate::script_cache;
use stdx::num::u64_to_f64;

const USAGE: &str = "\
usage: papyrus_analyzer cache <COMMAND>

The language server keeps the texts of large script directories in a cache, to
start faster. It is always safe to delete: the next start reads the scripts again.

commands:
  clean         delete the cache
  dir           print the directory of the cache

options:
  -h, --help    print this help";

/// Runs the subcommand and returns the process exit code.
pub(crate) fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let clean = match args.as_slice() {
        ["clean"] => true,
        ["dir"] => false,
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let Some(dir) = script_cache::cache_dir() else {
        eprintln!("error: no cache directory: the environment does not name the user's");
        return 1;
    };
    if !clean {
        println!("{}", dir.display());
        return 0;
    }
    let cleaned = script_cache::clean(&dir);
    println!(
        "deleted {} files, {:.1} MB, from {}",
        cleaned.files,
        u64_to_f64(cleaned.bytes) / 1e6,
        dir.display()
    );
    for error in &cleaned.errors {
        eprintln!("error: {error}");
    }
    i32::from(!cleaned.errors.is_empty())
}
