//! Compares two `.pex` files after [`normalize`](papyrus_pex::normalize):
//!
//! ```text
//! cargo run -p papyrus_pex --example pexdiff -- [--loose] A.pex B.pex
//! ```
//!
//! Prints the differing lines (`-` only in A, `+` only in B) and exits with
//! 1 when the files differ. `--loose` ignores which temporaries are used.

#![allow(clippy::print_stdout, clippy::print_stderr)]

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let loose = args.iter().any(|a| a == "--loose");
    args.retain(|a| a != "--loose");
    let [a, b] = args.as_slice() else {
        eprintln!("usage: pexdiff [--loose] A.pex B.pex");
        std::process::exit(2);
    };
    let load = |path: &str| {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let pex = papyrus_pex::PexFile::from_bytes(&bytes).map_err(|e| format!("{path}: {e}"))?;
        Ok::<_, String>(papyrus_pex::normalize::normalize_with(&pex, loose))
    };
    let (a, b) = match (load(a), load(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let diff = diff(&a, &b);
    if diff.is_empty() {
        println!("same");
        return;
    }
    for line in diff {
        println!("{line}");
    }
    std::process::exit(1);
}

/// A line diff by longest common subsequence, with one line of context.
fn diff(a: &[&str], b: &[&str]) -> Vec<String> {
    // `lcs[i][j]`: the length for `a[i..]` and `b[j..]`; 0 past the ends.
    let mut lcs = vec![vec![0u32; b.len()]; a.len()];
    let length = |lcs: &[Vec<u32>], i: usize, j: usize| {
        lcs.get(i).and_then(|row| row.get(j)).copied().unwrap_or(0)
    };
    for (i, x) in a.iter().enumerate().rev() {
        for (j, y) in b.iter().enumerate().rev() {
            let (next_i, next_j) = (i.saturating_add(1), j.saturating_add(1));
            let best = if x == y {
                length(&lcs, next_i, next_j).saturating_add(1)
            } else {
                length(&lcs, next_i, j).max(length(&lcs, i, next_j))
            };
            if let Some(cell) = lcs.get_mut(i).and_then(|row| row.get_mut(j)) {
                *cell = best;
            }
        }
    }
    let mut ops = Vec::new();
    let (mut i, mut j) = (0_usize, 0_usize);
    loop {
        let (next_i, next_j) = (i.saturating_add(1), j.saturating_add(1));
        match (a.get(i), b.get(j)) {
            (None, None) => break,
            (Some(x), Some(y)) if x == y => {
                ops.push((' ', *x));
                (i, j) = (next_i, next_j);
            }
            (x, Some(y)) if x.is_none() || length(&lcs, i, next_j) >= length(&lcs, next_i, j) => {
                ops.push(('+', *y));
                j = next_j;
            }
            (Some(x), _) => {
                ops.push(('-', *x));
                i = next_i;
            }
            // Taken by the arm of `+`.
            (None, Some(_)) => break,
        }
    }
    let changed = |k: usize| ops.get(k).is_some_and(|(c, _)| *c != ' ');
    (ops.iter().enumerate())
        .filter(|&(k, _)| {
            changed(k.saturating_sub(1)) || changed(k) || changed(k.saturating_add(1))
        })
        .map(|(_, (c, line))| format!("{c} {line}"))
        .collect()
}
