# CLAUDE.md

Read `AGENTS.md` first — it is the primary instruction file for this
repository. Do not assume another instruction file was auto-loaded.
If anything here conflicts with `AGENTS.md`, surface the conflict
instead of silently weakening the repo rules in `AGENTS.md`.

## Claude Code notes

- Preferred verification route, per `README.md`: gate analyzer
  changes against Godot 4.7.2's own analyzer as a black-box oracle
  over the GDScript corpus and probe projects, and gate hover /
  go-to-definition against the engine's own LSP. Name any divergence
  in the record instead of carrying it silently.
- Respect the clean-room provenance law stated in `README.md`.
- No `.claude/skills/` directory or `.agents/memory/` directory is
  shown in this repo's root listing; do not assume either exists.
