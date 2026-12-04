//! Navigation parity harness (SPEC §4, tranche B+1): beckett's
//! hover + definition answers against the Godot 4.7.2 oracle
//! captures (seat `oracle/oracle-nav-*.json`).
//!
//! Usage: `nav_parity <project_dir> <oracle.json>`
//!
//! Rules: definition targets must match exactly (file + range).
//! Every hover must match the oracle's full rendered document,
//! byte for byte after the file:// URI normalization below.
//! Since the ClassDB cure (v2 native data: doc prose, argument
//! defaults, true utility/builtin return types), native hovers
//! are held to the same full-text bar as script hovers — the
//! declaration-line gate of the original B+1 run is retired.
//! Every point must be answered; a point-by-point table and a
//! summary are printed, and the exit code is non-zero on any
//! mismatch. Answers are computed twice and must be identical
//! (twin-run).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beckett_core::{Hover, NativeDb, Project};
use serde_json::Value;

fn normalize(s: &str) -> String {
    // Replace the absolute file:// URI in each "Defined in
    // [res://REL](file://ABS)" with file://<proj>/REL so oracle
    // captures (made on a temp copy) compare against local answers.
    let mut out = s.to_string();
    while let Some(start) = out.find("](file://") {
        let uri_start = start + 3;
        let Some(end_rel) = out[uri_start..].find(')') else {
            break;
        };
        let uri_end = uri_start + end_rel;
        let Some(res_start) = out[..start].rfind("[res://") else {
            break;
        };
        let rel = out[res_start + 7..start].to_string();
        out.replace_range(uri_start..uri_end, &format!("file://<proj>/{rel}"));
    }
    out
}

fn oracle_defs(v: &Value) -> Vec<(String, u64, u64, u64, u64)> {
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        for loc in arr {
            let uri = loc["uri"].as_str().unwrap_or("");
            let rel = uri
                .strip_prefix("file://<proj>/")
                .or_else(|| uri.split("/proj/").nth(1))
                .unwrap_or(uri)
                .to_string();
            let r = &loc["range"];
            out.push((
                rel,
                r["start"]["line"].as_u64().unwrap_or(0),
                r["start"]["character"].as_u64().unwrap_or(0),
                r["end"]["line"].as_u64().unwrap_or(0),
                r["end"]["character"].as_u64().unwrap_or(0),
            ));
        }
    }
    out
}

fn beckett_defs(
    project: &Project,
    root: &Path,
    defs: &[beckett_core::Definition],
) -> Vec<(String, u64, u64, u64, u64)> {
    defs.iter()
        .map(|d| {
            let rel = d
                .path
                .strip_prefix(root)
                .unwrap_or(&d.path)
                .to_string_lossy()
                .into_owned();
            let f = project.file(&d.path).expect("definition target in project");
            let (sl, sc) = f.line_index.position(d.range.start);
            let (el, ec) = f.line_index.position(d.range.end);
            (rel, sl as u64, sc as u64, el as u64, ec as u64)
        })
        .collect()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: nav_parity <project_dir> <oracle.json>");
        return ExitCode::from(2);
    }
    let root = PathBuf::from(&args[1]);
    let oracle: Value =
        serde_json::from_str(&std::fs::read_to_string(&args[2]).expect("oracle file"))
            .expect("oracle json");
    let points = oracle
        .get("points")
        .and_then(|p| p.as_array())
        .expect("oracle points array");
    let project = Project::from_dir(NativeDb::bundled().clone(), &root).expect("project loads");

    let mut full = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for run in 0..2 {
        for pt in points {
            let id = pt["id"].as_str().unwrap_or("?");
            let file = pt["file"].as_str().unwrap_or("");
            let line = pt["line"].as_u64().unwrap_or(0) as u32;
            let character = pt["character"].as_u64().unwrap_or(0) as u32;
            let path = root.join(file);
            let Some(unit) = project.file(&path) else {
                failures.push(format!("{id}: file {file} not in project"));
                continue;
            };
            let offset = unit.line_index.offset(line, character);
            let defs = beckett_core::nav::definitions(&project, &path, offset);
            let hov = beckett_core::nav::hover(&project, &root, &path, offset);

            // --- definition: exact ---
            let want_defs = oracle_defs(&pt["definition"]);
            let got_defs = beckett_defs(&project, &root, &defs);
            if want_defs != got_defs {
                failures.push(format!(
                    "{id}: definition mismatch\n  want {want_defs:?}\n  got  {got_defs:?}"
                ));
                continue;
            }

            // --- hover: full text, byte for byte ---
            let oh = &pt["hover"];
            let ok = match (&hov, oh) {
                (None, Value::Null) => true,
                (Some(Hover::Empty), _) => oh
                    .pointer("/contents")
                    .is_some_and(|c| c.as_array().is_some_and(|a| a.is_empty())),
                (Some(Hover::Documents(docs)), _) => {
                    if let Some(arr) = oh.pointer("/contents").and_then(|c| c.as_array()) {
                        // Multi-candidate: bare string array.
                        let want: Vec<String> = arr
                            .iter()
                            .map(|v| normalize(v.as_str().unwrap_or("")))
                            .collect();
                        let got: Vec<String> = docs.iter().map(|d| normalize(d)).collect();
                        want == got
                    } else if let Some(value) =
                        oh.pointer("/contents/value").and_then(|v| v.as_str())
                    {
                        docs.len() == 1 && normalize(value) == normalize(&docs[0])
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !ok {
                failures.push(format!(
                    "{id}: hover mismatch\n  oracle {oh}\n  beckett {hov:?}"
                ));
                continue;
            }
            if run == 0 {
                full += 1;
            }
        }
    }

    println!("points: {} (full-text {})", points.len(), full);
    if failures.is_empty() {
        println!("nav parity: PASS (twin-run identical)");
        ExitCode::SUCCESS
    } else {
        for f in &failures {
            println!("FAIL {f}");
        }
        println!("nav parity: {} failure(s)", failures.len());
        ExitCode::FAILURE
    }
}
