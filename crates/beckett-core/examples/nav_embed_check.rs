//! In-process navigation proof (SPEC §4): the library alone - no
//! server - answers hover and definition over the Desperado corpus
//! copy. Mirrors `embed_check.rs` for the navigation surface.
//!
//! Usage: `nav_embed_check <corpus_dir>`

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beckett_core::{Hover, NativeDb, Project};

fn at(project: &Project, rel: &str, needle: &str, skip: usize) -> (PathBuf, usize) {
    let path = project
        .files()
        .iter()
        .find(|f| f.path.ends_with(rel))
        .unwrap_or_else(|| panic!("{rel} in project"))
        .path
        .clone();
    let text = &project.file(&path).unwrap().text;
    (path.clone(), text.find(needle).unwrap() + skip)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: nav_embed_check <corpus_dir>");
        return ExitCode::from(2);
    }
    let root = PathBuf::from(&args[1]);
    let project = Project::from_dir(NativeDb::bundled().clone(), &root).expect("project loads");
    let mut failed = 0usize;
    let mut check = |name: &str, ok: bool| {
        println!("{} {name}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            failed += 1;
        }
    };

    // A cross-file call: `LaForma.name_of(` in scroller_hud.gd
    // lands on the declaration in la_forma.gd.
    let (path, off) = at(&project, "scroller_hud.gd", "LaForma.name_of(", 10);
    let defs = beckett_core::nav::definitions(&project, &path, off);
    check(
        "cross-file definition lands in la_forma.gd",
        defs.len() == 1 && defs[0].path.ends_with("la_forma.gd"),
    );
    if defs.len() == 1 {
        let target = project.file(&defs[0].path).unwrap();
        let (line, _) = target.line_index.position(defs[0].range.start);
        let text_line = target.text.lines().nth(line as usize).unwrap_or("");
        check(
            "target line declares name_of",
            text_line.contains("func name_of"),
        );
    }

    // Hover on the class identifier renders the class document.
    let (path, off) = at(&project, "la_forma.gd", "class_name LaForma", 12);
    match beckett_core::nav::hover(&project, &root, &path, off) {
        Some(Hover::Documents(docs)) => {
            check(
                "class hover renders class + doc",
                docs.len() == 1 && docs[0].starts_with("\tclass LaForma"),
            );
        }
        other => check(
            &format!("class hover renders class + doc (got {other:?})"),
            false,
        ),
    }

    // An unresolved identifier is an honest empty, never a guess.
    let src = "extends Node\n\nfunc f() -> void:\n\tnope_nothing.here()\n";
    let p2 = Project::from_sources(
        NativeDb::bundled().clone(),
        vec![(PathBuf::from("x.gd"), src.to_string())],
        None,
    );
    let off = src.find("nope_nothing").unwrap() + 3;
    check(
        "unresolved identifier: no definitions",
        beckett_core::nav::definitions(&p2, Path::new("x.gd"), off).is_empty(),
    );
    check(
        "unresolved identifier: empty hover",
        beckett_core::nav::hover(&p2, Path::new("/r"), Path::new("x.gd"), off)
            == Some(Hover::Empty),
    );

    if failed == 0 {
        println!("nav embed check: PASS");
        ExitCode::SUCCESS
    } else {
        println!("nav embed check: {failed} failure(s)");
        ExitCode::FAILURE
    }
}
