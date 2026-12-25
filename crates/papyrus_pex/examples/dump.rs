#![allow(clippy::print_stderr)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: dump FILE.pex")?;
    let bytes = std::fs::read(path)?;
    let pex = papyrus_pex::PexFile::from_bytes(&bytes)?;
    for (i, s) in pex.string_table.iter().enumerate() {
        eprint!("{i}:{s:?} ");
    }
    eprintln!();
    for f in pex.debug_info.iter().flat_map(|d| &d.functions) {
        eprintln!(
            "obj={} state={}({:?}) fn={} ty={:?} n={}",
            f.object_name,
            f.state_name,
            pex.str(f.state_name),
            pex.str(f.function_name),
            f.function_type,
            f.instruction_line_numbers.len()
        );
    }
    for s in pex.objects.iter().flat_map(|o| &o.states) {
        eprintln!("state id {} {:?}", s.name, pex.str(s.name));
    }
    let rt = pex.to_bytes()?;
    eprintln!("roundtrip equal: {}", rt == bytes);
    Ok(())
}
