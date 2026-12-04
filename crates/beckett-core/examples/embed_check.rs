//! Embedding proof (SPEC §6): consume the library core in-process —
//! no LSP, no subprocess — and produce diagnostics for one corpus
//! file. This is the making-tools face of the core.
//!
//! Usage: `embed_check <project_dir> <relative_file> <expected_diag_count>`

use std::path::PathBuf;
use std::process::ExitCode;

use beckett_core::{NativeDb, Project};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 {
        eprintln!("usage: embed_check <project_dir> <relative_file> <expected_diag_count>");
        return ExitCode::from(2);
    }
    let dir = PathBuf::from(&args[0]);
    let rel = &args[1];
    let expected: usize = args[2].parse().expect("count");
    let native = NativeDb::bundled().clone();
    let project = Project::from_dir(native, &dir).expect("project loads");
    let path = dir.join(rel);
    let file = project.file(&path).expect("file in project");
    let diags = beckett_core::analyze_file(&project, file);
    for d in &diags {
        let (line, ch) = file.line_index.position(d.span.start);
        println!("{rel}:{line}:{ch} sev{} {}", d.severity as u32, d.message);
    }
    if diags.len() == expected {
        println!("EMBED-CHECK: PASS ({expected} diagnostics via the library API)");
        ExitCode::SUCCESS
    } else {
        println!(
            "EMBED-CHECK: FAIL ({} diagnostics, expected {expected})",
            diags.len()
        );
        ExitCode::FAILURE
    }
}
