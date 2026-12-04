//! Navigation parity harness (SPEC §4, tranche B+1): beckett's
//! hover + definition answers against the Godot 4.7.2 oracle
//! captures (seat `oracle/oracle-nav-*.json`).
//!
//! Usage: `nav_parity <project_dir> <oracle.json>`
//!
//! Rules: definition targets must match exactly (file + range).
//! Hover for script symbols must match the full rendered document;
//! hover for native symbols must match the declaration line (the
//! ClassDB dump carries no documentation prose or argument
//! defaults, so native prose is a named divergence class, not a
//! failure). Every point must be answered; a point-by-point table
//! and a summary are printed, and the exit code is non-zero on any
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

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

/// The declaration line of a native hover, normalized across the
/// two named divergence classes: the ClassDB dump carries no
/// argument defaults (strip ` = ...` inside the parameter list)
/// and records void returns as Variant (unify the arrow tail).
fn native_line(s: &str) -> String {
    let line = first_line(s);
    let mut out = String::with_capacity(line.len());
    let mut depth = 0i32;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => {
                depth += 1;
                out.push(c);
            }
            ')' => {
                depth -= 1;
                out.push(c);
            }
            ' ' if depth == 1 && chars.peek() == Some(&'=') => {
                // Skip " = <default>" up to the next top-level , or )
                let mut d = depth;
                for c2 in chars.by_ref() {
                    match c2 {
                        '(' => d += 1,
                        ')' => {
                            if d == depth {
                                // This ) closes the parameter list;
                                // emit it and stop skipping.
                                out.push(')');
                                depth -= 1;
                                break;
                            }
                            d -= 1;
                        }
                        ',' if d == depth => {
                            out.push(',');
                            break;
                        }
                        _ => {}
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out.replace(" -> Variant", " -> void")
}

/// Declaration line for a `@GlobalScope` utility hover: the
/// ClassDB dump flattens every utility return type to Variant
/// (all 114, verified), so the return tail is normalized away and
/// the rest of the line must match exactly.
fn utility_line(s: &str) -> String {
    let line = native_line(s);
    match line.rfind(" -> ") {
        Some(i) => format!("{} -> *", &line[..i]),
        None => line,
    }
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
    let mut native_decl = 0usize;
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

            // --- hover ---
            let oh = &pt["hover"];
            let is_script = oh.to_string().contains("Defined in [res://");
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
                        if docs.len() != 1 {
                            false
                        } else if is_script {
                            normalize(value) == normalize(&docs[0])
                        } else if first_line(value).starts_with("\tfunc @GlobalScope.") {
                            utility_line(value) == utility_line(&docs[0])
                        } else {
                            native_line(value) == native_line(&docs[0])
                        }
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
                if is_script {
                    full += 1;
                } else {
                    native_decl += 1;
                }
            }
        }
    }

    println!(
        "points: {} (script full-text {}, native/local declaration-line {})",
        points.len(),
        full,
        native_decl
    );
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
