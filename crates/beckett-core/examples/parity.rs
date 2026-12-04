//! Parity harness (SPEC §5/§6): run the analyzer over a project
//! directory and compare, file by file, against an oracle JSON
//! captured from Godot 4.7.2's analyzer.
//!
//! Usage: `parity <project_dir> <oracle.json> [<project_dir> <oracle.json> ...]`
//!
//! A match is exact: (severity, message, start, end) multisets equal.
//! Sole tolerance (SPEC §5): files named `err_syntax_*` — at least one
//! severity-1 diagnostic, and the first diagnostic's line must match.
//! Also performs the twin-run determinism check on the first project.
//! Exit code 0 iff every project matches.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beckett_core::{NativeDb, Project};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct OracleDiag {
    severity: u32,
    message: String,
    range: OracleRange,
}

#[derive(Debug, Deserialize)]
struct OracleRange {
    start: OraclePos,
    end: OraclePos,
}

#[derive(Debug, Deserialize)]
struct OraclePos {
    line: u32,
    character: u32,
}

type DiagTuple = (u32, String, u32, u32, u32, u32);

fn mine_tuples(project: &Project, dir: &Path) -> BTreeMap<String, Vec<DiagTuple>> {
    let results = beckett_core::analyze_project(project);
    let mut out: BTreeMap<String, Vec<DiagTuple>> = BTreeMap::new();
    for file in project.files() {
        let rel = file
            .path
            .strip_prefix(dir)
            .unwrap_or(&file.path)
            .to_string_lossy()
            .replace('\\', "/");
        let diags = results.get(&file.path).cloned().unwrap_or_default();
        let tuples = diags
            .iter()
            .map(|d| {
                let (sl, sc) = file.line_index.position(d.span.start);
                let (el, ec) = file.line_index.position(d.span.end);
                (d.severity as u32, d.message.clone(), sl, sc, el, ec)
            })
            .collect();
        out.insert(rel, tuples);
    }
    out
}

fn canonical_dump(project: &Project, dir: &Path) -> String {
    let map = mine_tuples(project, dir);
    let mut s = String::new();
    for (path, diags) in &map {
        let mut diags = diags.clone();
        diags.sort();
        for d in diags {
            s.push_str(&format!(
                "{}|{}|{}|{}:{}-{}:{}\n",
                path, d.0, d.1, d.2, d.3, d.4, d.5
            ));
        }
    }
    s
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 || !args.len().is_multiple_of(2) {
        eprintln!("usage: parity <project_dir> <oracle.json> [...]");
        return ExitCode::from(2);
    }
    let native = NativeDb::bundled().clone();
    let mut all_ok = true;
    let mut twin_checked = false;
    for pair in args.chunks(2) {
        let dir = PathBuf::from(&pair[0]);
        let oracle_text = match std::fs::read_to_string(&pair[1]) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("cannot read {}: {e}", pair[1]);
                return ExitCode::from(2);
            }
        };
        let oracle: BTreeMap<String, Vec<OracleDiag>> = match serde_json::from_str(&oracle_text) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("cannot parse {}: {e}", pair[1]);
                return ExitCode::from(2);
            }
        };
        let project = match Project::from_dir(native.clone(), &dir) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("cannot load project {}: {e}", dir.display());
                return ExitCode::from(2);
            }
        };
        if !twin_checked {
            let a = canonical_dump(&project, &dir);
            let b = canonical_dump(&project, &dir);
            if a == b {
                println!("TWIN-RUN: byte-identical ({} bytes)", a.len());
            } else {
                println!("TWIN-RUN: MISMATCH");
                all_ok = false;
            }
            twin_checked = true;
        }
        let mine = mine_tuples(&project, &dir);
        let mut files_ok = 0usize;
        let mut files_total = 0usize;
        let mut diags_ok = 0usize;
        let mut diags_total = 0usize;
        let mut keys: Vec<&String> = oracle.keys().collect();
        keys.sort();
        keys.dedup();
        // Files the oracle never covered (outside the corpus of
        // record) are reported, not gated.
        for (rel, diags) in &mine {
            if !oracle.contains_key(rel) && !diags.is_empty() {
                println!(
                    "UNORACLED {rel}: {} diagnostics (informational only)",
                    diags.len()
                );
                for d in diags {
                    println!("    sev{} {}:{}-{}:{} {:?}", d.0, d.2, d.3, d.4, d.5, d.1);
                }
            }
        }
        for rel in keys {
            files_total += 1;
            let expected: Vec<DiagTuple> = oracle
                .get(rel)
                .map(|ds| {
                    ds.iter()
                        .map(|d| {
                            (
                                d.severity,
                                d.message.clone(),
                                d.range.start.line,
                                d.range.start.character,
                                d.range.end.line,
                                d.range.end.character,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut actual = mine.get(rel).cloned().unwrap_or_default();
            let mut expected_sorted = expected.clone();
            actual.sort();
            expected_sorted.sort();
            diags_total += expected.len();
            let stem = Path::new(rel)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if stem.starts_with("err_syntax_") {
                // SPEC §5 parser tolerance.
                let my_first_line = actual.iter().filter(|d| d.0 == 1).map(|d| d.2).min();
                let oracle_first_line = expected.iter().map(|d| d.2).min();
                if my_first_line.is_some() && my_first_line == oracle_first_line {
                    files_ok += 1;
                    diags_ok += expected.len();
                    println!("TOLERATED {rel} (parser messages differ by design)");
                } else {
                    println!(
                        "DIFF {rel}: syntax tolerance failed (mine first error line {my_first_line:?}, oracle {oracle_first_line:?})"
                    );
                    all_ok = false;
                }
                continue;
            }
            if actual == expected_sorted {
                files_ok += 1;
                diags_ok += expected.len();
            } else {
                all_ok = false;
                println!("DIFF {rel}:");
                println!("  expected ({}):", expected_sorted.len());
                for d in &expected_sorted {
                    println!("    sev{} {}:{}-{}:{} {:?}", d.0, d.2, d.3, d.4, d.5, d.1);
                }
                println!("  actual ({}):", actual.len());
                for d in &actual {
                    println!("    sev{} {}:{}-{}:{} {:?}", d.0, d.2, d.3, d.4, d.5, d.1);
                }
            }
        }
        println!(
            "PROJECT {}: files {files_ok}/{files_total} exact, oracle diagnostics {diags_ok}/{diags_total} matched",
            dir.display()
        );
    }
    if all_ok {
        println!("PARITY: PASS");
        ExitCode::SUCCESS
    } else {
        println!("PARITY: FAIL");
        ExitCode::FAILURE
    }
}
