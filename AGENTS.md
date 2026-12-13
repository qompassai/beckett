# AGENTS.md

## What this repo is

Beckett is a clean-room GDScript language server in Rust: a library
core (`beckett-core`) that the estate's making tools embed
in-process, plus a thin stdio LSP binary (`beckett`) that editors
run — diagnostics, hover, and definitions.

The dialect of record is **Godot 4.7's GDScript**.

## Layout

- `crates/beckett-core` — the library core.
- `crates/beckett` — the stdio LSP binary.
- `Cargo.toml` — Cargo workspace (`resolver = "2"`, members are the
  two crates above; workspace version 0.1.0, edition 2024,
  Apache-2.0).
- `rust-toolchain.toml` — toolchain pin.
- `flake.nix` — fleet-pinned reproducible dev environment.
- `README.md` — parity evidence, clean-room provenance law, and the
  gate records summarised below.

## Parity gating (from README.md)

Beckett's analyzer is gated against Godot 4.7.2's own analyzer,
captured as a black-box oracle over the estate's GDScript corpus
(the Desperado project: 26 files, 5,046 lines) plus two probe
projects.

- Phase B gate (2026-12-04): corpus 26/26 files exact, 10/10
  diagnostics matched on (severity, message, range); probe sets
  28/28 files / 32/32 diagnostics and 11/11 / 4/4 exact; planted
  controls trip exactly; twin-run diagnostic dumps are
  byte-identical. Zero divergences were carried out of the gate.
- The only tolerance is parser error *message strings* on
  syntax-error files (severity and first-diagnostic line still
  match).
- B+1 gate (2026-12-04): hover and go-to-definition joined, gated
  the same way against the engine's own LSP as oracle; every
  definition target and script-symbol hover exact, with three named
  divergences for native-symbol hover recorded in README.md — named,
  not silent.

## Conventions

- Clean-room provenance law: see `README.md` for the full statement;
  do not weaken it.
- Divergences from the oracle are named in the record, never carried
  silently.
- No build, test, or run command beyond the Cargo workspace and the
  flake dev environment is named in the evidence; do not invent one.
- No `.agents/memory/` or skills directory is shown in this repo's
  root listing; check before assuming one exists.
