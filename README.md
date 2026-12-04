# beckett

A clean-room GDScript language server in Rust: a library core
(`beckett-core`) that the estate's making tools embed in-process, plus a
thin stdio LSP binary (`beckett`) that editors run. Named for Samuel
Beckett — Godot is named for his play, and this is the annotation layer
that shows up while you wait: diagnostics, hover, and definitions,
rendered between your lines.

The dialect of record is **Godot 4.7's GDScript**.

## Parity evidence

beckett's analyzer is gated against Godot 4.7.2's own analyzer, captured
as a black-box oracle over the estate's GDScript corpus (the Desperado
project: 26 files, 5,046 lines, a fully-typed dialect) plus two probe
projects. At the Phase B gate (2026-12-04):

- Corpus: **26/26 files exact; 10/10 diagnostics matched** on
  (severity, message, range).
- Probe sets: **28/28 files / 32/32 diagnostics** and **11/11 / 4/4**
  exact.
- Planted controls (an unused local; an undefined function call) trip
  exactly, with every clean sibling at zero.
- Twin-run diagnostic dumps are byte-identical.
- The only tolerance is parser error *message strings* on syntax-error
  files (severity and first-diagnostic line still match); the strings
  are descriptive, not the engine's verbatim text.

Zero divergences against the oracle set were carried out of the gate.

At the B+1 gate (2026-12-04), hover and go-to-definition joined,
gated the same way - the engine's own LSP as oracle over 59 probe
points plus 26 corpus points:

- Every definition target exact (file + range), including inherited
  members, autoloads, enum variants, inner classes, and the
  project-wide candidate list the engine answers with when a
  member is not found on the receiver's type.
- Every script-symbol hover byte-exact: signatures as written,
  evaluated constant values, documentation comments.
- Native-symbol hover is exact on the declaration line. The
  ClassDB tables carry no documentation prose and no argument
  defaults, and they flatten every utility function's return type
  to Variant - three named divergences, not silent ones.
- Planted controls: declarations moved by three inserted lines
  move both answers by exactly three lines; a renamed symbol
  resolves nowhere under its old name.

## Clean-room provenance law

The implementation derives **only** from:

- (a) the official Godot documentation and GDScript language reference;
- (b) observed behaviour of Godot 4.7.2's own analyzer, obtained
  through probes run for this project (the oracle was captured through
  the engine's own LSP, as a black box);
- (c) the estate's own GDScript corpus.

No source of gdls, gdscript-lsp, or any other GDScript
parser/analyzer implementation was read at any point. Other servers
were run only as black-box comparators; their outputs are test
fixtures, never inputs to the implementation. The engine's
`--dump-extension-api` output is used as *data* (the official class
reference in JSON form) for the native-class tables. Every analyzer
rule traces to a probe result or a documented language behaviour;
anything unprobed is named as a remainder, never silently
approximated.

## Layout

- `crates/beckett-core` — lexer → parser → AST → analyzer, plus the
  native-class tables. The embedding face: `analyze_project` /
  `analyze_file` / `document_symbols` over a `Project`. The parity
  harness and the embedding proof live in its `examples/`.
- `crates/beckett` — the stdio LSP binary: initialize, full-sync
  didOpen/didChange/didClose with publishDiagnostics, documentSymbol,
  shutdown/exit. (Hover/definition, completion/references/rename, and
  semantic tokens are later tranches, in that order.)

## Status

0.1.0, development register. Known remainders include warning codes
beyond the probed set, `@warning_ignore` suppression, member-variable
`:=` inference, and native-method argument checking (probed leniency) —
each is recorded in the project's spec and build log, not hidden.

## License

Apache-2.0. See `LICENSE`.
