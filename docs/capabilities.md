# Capability doc — beckett

- **Server:** beckett 0.1.0 (`ai.qompass/beckett`) — **not an MCP server**
- **Implementation:** hand-rolled stdio LSP binary in Rust (`crates/beckett/src/main.rs`) over the `beckett-core` library; no rmcp, no MCP code anywhere in the tree
- **Protocol era:** none applicable — the wire protocol is LSP (JSON-RPC with `Content-Length` framing), not MCP 2026-07-28
- **Transport:** stdio
- **Surface of record:**
  - The installed server at `/opt/beckett/bin/beckett` (specs at `/opt/beckett/specs/`, generated 2026-12-11 from source commit `d172b6f`)
  - This repo's source at local `main` (`5d2e62d`)
- **Probe date:** 2026-12-11
- **Probe basis: LIVE + source.**
  - A live MCP probe of the installed binary answered nothing (see §1 evidence); a live LSP probe of the same binary answered correctly and completely for its actual surface.
  - Every claim below traces to that probe or to source in this tree — file named where it matters.
- **Headline verdict:**
  - Beckett is a clean-room GDScript language server for Godot 4.7's GDScript: a library core (`beckett-core`) the estate's making tools embed in-process, plus a thin stdio LSP binary editors run.
  - It has no MCP tools, prompts, resources, `server/discover`, or `get_info`. Documenting it in this format is the fleet rollout's not-a-server disposition for it, with the evidence stated, not a claim that an MCP surface exists.
- **Scope:** this doc is descriptive and prescriptive only; it changes no code.

---

## Format spec — the fixed section set for every fleet capability doc

- Every fleet MCP server carries one capability doc in its repo's docs, following this exact section set, in this order:
  - **0. Header**
    - Server name, version, registry name, implementation, protocol era, transport
    - The surface of record (installed binary / card / specs) and the date of the probe the doc rests on
    - Example:
    ```markdown
    # Capability doc — beckett

    - **Server:** beckett 0.1.0 (`ai.qompass/beckett`) — **not an MCP server**
    - **Implementation:** hand-rolled stdio LSP binary in Rust (`crates/beckett/src/main.rs`)
    - **Transport:** stdio
    - **Surface of record:** the installed server at `/opt/beckett/bin/beckett` (probe date 2026-12-11)
    ```
  - **1. Instructions**
    - The server's `instructions` string, drafted to the surveyed pattern (see the fleet instructions survey)
    - First line ≤ 250 chars carrying the key rule (some clients show only the first 250 chars of a deferred server's first line)
    - Call rules paired with skip rules
    - Failure behaviour stated
    - Total ≤ 2,048 chars (the known client truncation ceiling)
    - The doc prints the string verbatim and its two counts
    - Example (excerpt — the string as entered, first and last lines shown):
    ```json
    "instructions": "Beckett is not an MCP server: it is a clean-room GDScript language server — use its LSP surface (initialize, hover, definition, documentSymbol), never MCP tools.\n…\nThere are no MCP tools, prompts, or resources to discover. If a client config generated from beckett's card tries server/discover or tools/list, the card is wrong, not the server — stop and report the card."
    ```
  - **2. Capability declarations**
    - Field by field, alphabetical (completions, experimental, extensions, logging, prompts, resources, tools)
    - Current declaration (from a live discover/probe or the code)
    - Recommended declaration
    - The behaviour that backs it — or why it stays undeclared
    - No recommended declaration without the behaviour that backs it
    - Example (one field, entered as beckett enters it):
    ```json
    "tools": {}
    ```
    - Example (the field's doc entry, as beckett's §2 states it):
    ```markdown
    - **Current:** not declarable — there is no discover result to carry a declaration
    - **Recommended:** declare nothing; correct the card instead (§6 gap 1)
    - **Why:** a live `tools/list` is never answered; the binary exits rc 1 on unframed MCP input.
    ```
  - **3. Per-tool annotations**
    - A table over *every* tool from a live `tools/list`
    - The four hints (readOnly, destructive, idempotent, openWorld)
    - Current value (or "unset → spec default") and recommended value
    - Each justified by what the tool does in code
    - The meaning of each hint, with its spec citation
    - Example (one tool's row, and the profile it comes from):
    ```markdown
    | (no rows — the live `tools/list` surface is empty because there is no MCP surface) |
    ```
    ```json
    "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
    ```
  - **4. Completions candidates**
    - Which prompt arguments / resource-template variables should complete, and from which server-held set
    - If no surface exists where completions apply, the doc says so plainly, with the evidence
    - Example (the exchange a candidate would serve):
    ```json
    → { "method": "completion/complete",
        "params": {
          "ref": { "type": "ref/prompt", "name": "recall" },
          "argument": { "name": "note", "value": "dec" } } }

    ← { "result": { "completion": {
          "values": ["decisions.md", "december-walk.md"],
          "total": 2, "hasMore": false } } }
    ```
    - Example (the no-surface verdict, as beckett's doc states it):
    ```markdown
    - **Verdict: none.** There are no MCP prompts or resource templates, and the LSP surface itself declares no `completionProvider` — `textDocument/completion` is answered `-32601` in `crates/beckett/src/main.rs`.
    ```
  - **5. Structured-output candidates**
    - Which tools should declare `outputSchema` and return `structuredContent` (schema shape sketched for the top candidates)
    - Which stay text, and why
    - Example (one candidate's declaration, conditional on an MCP face ever being commissioned — beckett declares none today):
    ```json
    "outputSchema": { "type": "object", "properties": { "uri": { "type": "string" }, "diagnostics": { "type": "array" } }, "required": ["uri", "diagnostics"] }
    ```
  - **6. Gaps summary**
    - The delta between current and recommended, ordered by value
    - The implementation backlog this doc creates
    - Example (one gap entry):
    ```markdown
    - **1. Beckett is enrolled as an MCP server; it is not one.**
      - Its own specs contradict themselves about its interface, and a client wired from the card alone fails against the binary.
      - Fix: correct the discovery record to LSP-only. No server code change.
    ```

---

## 1. Instructions

- **Current state: none — and nowhere to enter one.**
  - There is no `server/discover` or `initialize` result in MCP form, and no `get_info` anywhere in the tree: `rg` for `get_info`, `ServerHandler`, and `rmcp` over `crates/` and the workspace `Cargo.toml` returns no matches in beckett's own code (the only `…ServerHandler` strings in the tree are Godot class names inside `crates/beckett-core/assets/native_api.json`, which is engine data).
  - The LSP `initialize` result in `crates/beckett/src/main.rs` carries `capabilities` and `serverInfo` only; LSP has no `instructions` field for beckett to set.
- **Live-probe evidence (2026-12-11, installed `/opt/beckett/bin/beckett`):**
  - MCP probe — `server/discover`, `tools/list`, `prompts/list`, `resources/list`, and `resources/templates/list`, each with era-2026-07-28 `_meta` (`io.modelcontextprotocol/protocolVersion`, `io.modelcontextprotocol/clientCapabilities`, `io.modelcontextprotocol/clientInfo`), sent as newline-delimited JSON-RPC over stdio:
    - The server exited rc 1, with stdout empty and stderr empty.
    - The mechanism is in source: `read_message` in `crates/beckett/src/main.rs` reads only `Content-Length`-framed LSP messages and returns `None` without a header, so unframed MCP lines are never a message; at EOF without a prior `shutdown`, `main` returns `ExitCode::FAILURE`.
  - LSP control probe — the same binary, `Content-Length`-framed:
    - `initialize` → `{"capabilities":{"definitionProvider":true,"documentSymbolProvider":true,"hoverProvider":true,"textDocumentSync":1},"serverInfo":{"name":"beckett","version":"0.1.0"}}`
    - `shutdown` → `null`; clean exit rc 0 after `exit`.
- **Counts:** 1,129 chars total; first line 161 chars.
  - Both counts are for the draft below, which has no field to enter today; they are printed so the string is ready, within both ceilings, if an MCP face is ever commissioned — and so the card-correction work in §6 has exact wording to reuse in prose form.
- **Cite:** [MCP schema — `instructions` on the discover/initialize result](https://modelcontextprotocol.io/specification/2026-07-28/schema)
- **What you enter** (DRAFT ONLY — no such field exists on beckett today; do not enter it anywhere):

```json
"instructions": "Beckett is not an MCP server: it is a clean-room GDScript language server — use its LSP surface (initialize, hover, definition, documentSymbol), never MCP tools.\nBeckett analyses Godot 4.7 GDScript. Open documents with textDocument/didOpen; diagnostics arrive as textDocument/publishDiagnostics notifications — they are pushed, not requested, so do not poll for them.\nFor hover or definition, send the document URI and position after didOpen; a null hover means a non-symbol position and an empty definition array means no script definition — read both as answers, not errors.\nIf the question is not about GDScript in a Godot 4.7 project, do not call beckett at all; use the working tree's own tools.\nBeckett speaks Content-Length-framed LSP over stdio and exits with failure on EOF without shutdown. Send shutdown, then exit, to close cleanly; any other LSP method returns -32601 method not found until its tranche lands.\nThere are no MCP tools, prompts, or resources to discover. If a client config generated from beckett's card tries server/discover or tools/list, the card is wrong, not the server — stop and report the card."
```

- **Drafting notes:**
  - The draft's first line carries the key rule — the not-an-MCP-server fact — because that is the single fact a client most needs before it tries to wire beckett as one.
  - Every method named in the draft is implemented in `crates/beckett/src/main.rs` (`initialize`, `textDocument/didOpen`, `textDocument/hover`, `textDocument/definition`, `textDocument/documentSymbol`, `shutdown`, `exit`); no unimplemented tranche (completion, references, rename, semantic tokens — named as later tranches in `README.md`) is presented as callable.

## 2. Capability declarations

- **Source:** the live probe above — there is no discover result to quote.
  - For contrast, the LSP `initialize` result (the only capabilities object beckett ever emits) is:
- **What you enter** — the LSP capabilities object, exactly as `crates/beckett/src/main.rs` builds it (this is LSP, not an MCP `capabilities` declaration):

```json
"capabilities": {
  "textDocumentSync": 1,
  "documentSymbolProvider": true,
  "hoverProvider": true,
  "definitionProvider": true
}
```

- **Net:**
  - No MCP field below is declared, declarable, or recommended.
  - The declaration-class gap is not in beckett at all — it is in its discovery record (§6 gap 1): `/opt/beckett/specs/server.json` is written in the MCP registry schema and its own `description` says the surface "is LSP over stdio, not MCP", while `/opt/beckett/specs/agent-card.json`'s extension `description` says "This agent's interface is MCP over stdio, not A2A" and its two skills carry the tag `"mcp"` — even though the same card's extension `params` say `"implementation": "lsp"`, `"interface": "lsp"`.

### completions

- **Current:** not declarable — no MCP discover result exists
- **Recommended:** declare nothing
- **Why:**
  - No MCP prompt arguments or resource-template variables exist (§4).
  - On the LSP side, beckett also offers no completion: `textDocument/completion` falls to the `-32601` arm in `crates/beckett/src/main.rs`, and `README.md` names completion a later tranche.
- **Cite:** [MCP — Completion](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/completion)
- **What you enter** (beckett enters nothing):

```json
"completions": {}
```

### experimental

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - Beckett offers no MCP capability, experimental or otherwise.
  - Its non-MCP surface is standard LSP plus one pre-loop flag: `--version` / `-V`, answered before the LSP loop starts because the theodolite bridge requires a version probe (`crates/beckett/src/main.rs`, `main`).
- **Cite:** [MCP schema — `experimental` capability map](https://modelcontextprotocol.io/specification/2026-07-28/schema)
- **What you enter** (beckett enters nothing):

```json
"experimental": {}
```

### extensions

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - No MCP Apps board, resource, or `_meta.ui` link exists in the tree; `rg` for `modelcontextprotocol` over beckett's own code returns nothing.
  - The `https://qompass.ai/extensions/mcp-interface/v1` entry in the agent card is a card-level discovery extension, not an MCP `extensions` declaration by the server — and its own text is part of the §6 gap-1 contradiction.
- **Cite:** [MCP — Extensions overview](https://modelcontextprotocol.io/extensions/overview)
- **What you enter** (beckett enters nothing):

```json
"extensions": { "io.modelcontextprotocol/ui": { "mimeTypes": ["text/html;profile=mcp-app"] } }
```

### logging

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - Beckett emits no `notifications/message`; it writes nothing to stderr in normal operation (both live probes captured empty stderr).
  - Its only notifications are LSP `textDocument/publishDiagnostics`.
- **Cite:** [MCP — Logging](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/logging)
- **What you enter** (beckett enters nothing):

```json
"logging": {}
```

### prompts

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - The server defines no prompts; the live `prompts/list` probe was never answered (§1).
  - Its guidance to callers, if a face ever carries it, is the §1 draft — not prompt templates it does not have.
- **Cite:** [MCP — Prompts](https://modelcontextprotocol.io/specification/2026-07-28/server/prompts)
- **What you enter** (beckett enters nothing):

```json
"prompts": { "listChanged": false }
```

### resources

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - Beckett serves no resources; the live `resources/list` and `resources/templates/list` probes were never answered (§1).
  - The files it reads — the project's GDScript sources and `project.godot`, via `Project::from_dir` in `beckett-core` — are read from disk as a language server, not served as MCP resources.
- **Cite:** [MCP — Resources](https://modelcontextprotocol.io/specification/2026-07-28/server/resources)
- **What you enter** (beckett enters nothing):

```json
"resources": {}
```

### tools

- **Current:** not declarable
- **Recommended:** declare nothing
- **Why:**
  - Beckett has zero MCP tools: no tool definitions exist in source, and the live `tools/list` probe was never answered (§1, §3).
  - What it has instead is the LSP request set and the `beckett-core` embedding API (`analyze_project` / `analyze_file` / `document_symbols`, re-exported in `crates/beckett-core/src/lib.rs`) — neither is an MCP tool surface.
- **Cite:** [MCP — Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- **What you enter** (beckett enters nothing):

```json
"tools": {}
```

## 3. Per-tool annotations

- **Source:** live `tools/list` against the installed server — **0 tools**, because the probe is never answered and the process exits rc 1 (§1).
- **In source:** there are no tool definitions, no annotation helpers, and no `call_tool` path anywhere in `crates/beckett/` or `crates/beckett-core/`; both crates depend only on `serde` and `serde_json` (their `Cargo.toml` files).
- **Defaults:** "spec default" never applies, because there is no tool for a default to attach to.
- **Cite:** [MCP — Tools (annotations)](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- **What you enter — the read profile** (for reference only; beckett enters it on nothing):

```json
"annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
```

- **What you enter — the write profile** (for reference only; beckett enters it on nothing):

```json
"annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false }
```

- **What each hint means** (spec wording, [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)):
  - **`readOnlyHint`** — if true, the tool does not modify its environment.
    - Default when omitted: **false**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`destructiveHint`** — if true, the tool may perform destructive updates to its environment; if false, the tool performs only additive updates.
    - Meaningful only when `readOnlyHint` is false.
    - Default when omitted: **true**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`idempotentHint`** — if true, calling the tool repeatedly with the same arguments will have no additional effect on its environment.
    - Meaningful only when `readOnlyHint` is false.
    - Default when omitted: **false**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`openWorldHint`** — if true, the tool may interact with an "open world" of external entities; if false, the tool's domain of interaction is closed.
    - The schema's own example: the world of a web search tool is open, whereas that of a memory tool is not.
    - Default when omitted: **true**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **Standing caveat (the schema's own note):** all annotation properties are *hints* — they are not guaranteed to faithfully describe tool behaviour, and clients should never make tool-use decisions based on annotations received from untrusted servers.
    - Cite: [MCP — Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

### The full live `tools/list` surface

- **Verdict:** the table is empty — completely, not partially.

| Tool | readOnly | destructive | idempotent | openWorld | Justification (from the tool definitions) |
|---|---|---|---|---|---|
| — no rows — | — | — | — | — | Live `tools/list` is never answered; no tool definitions exist in source. |

### The surface beckett actually serves (LSP — annotations do not apply)

- **Why this table exists:** so a reader does not mistake "no MCP tools" for "no surface". These are LSP requests/notifications handled in `crates/beckett/src/main.rs`; MCP annotation hints have no meaning for them and none is assigned.

| LSP method | Kind | Behaviour (from `crates/beckett/src/main.rs`) |
|---|---|---|
| `initialize` | request | Records the root (`rootUri` / `rootPath` / first workspace folder); replies with the §2 capabilities object and `serverInfo` `beckett 0.1.0`. |
| `initialized` | notification | No-op. |
| `textDocument/didOpen` | notification | Stores the buffer, then publishes diagnostics for every open document (`publish_all`). |
| `textDocument/didChange` | notification | Full-sync only: replaces the buffer with `contentChanges[0].text`, then republishes all diagnostics. |
| `textDocument/didClose` | notification | Drops the buffer; publishes an empty diagnostics array for that URI. |
| `textDocument/publishDiagnostics` | notification (server → client) | Diagnostics from `beckett_core::analyze_file`, each with range, severity, `source: "beckett"`, and message. |
| `textDocument/hover` | request | Delegates to `beckett_core::nav::hover`; one markdown document, an array for multi-candidate answers, empty `contents` for an unresolved identifier, `null` for a non-symbol position. |
| `textDocument/definition` | request | Delegates to `beckett_core::nav::definitions`; always an array, empty when the symbol has no script definition. |
| `textDocument/documentSymbol` | request | `beckett_core::document_symbols` rendered as LSP-shaped symbols with children. |
| `shutdown` | request | Sets the shutdown flag; replies `null`. |
| `exit` | notification | Ends the loop; exit code is success only after `shutdown`, failure otherwise. |
| anything else | request | `-32601` "method not found" when the message carries an id; silent when it does not. |

## 4. Completions candidates

- **Verdict: none — plainly, with the evidence.**
- **Why:**
  - Completions attach to prompt arguments and resource-template variables.
  - Beckett has no MCP prompts and no resource templates — indeed no MCP surface at all (§1–§3).
  - There is no argument surface a `completion/complete` handler could serve, so the `completions` capability stays not declarable (§2).
- **The near-miss on beckett's own protocol, recorded so it is not mistaken for a candidate:**
  - LSP itself has a completion request, `textDocument/completion`.
  - Beckett does not serve it: it falls to the `-32601` arm in `crates/beckett/src/main.rs`, the `initialize` result declares no `completionProvider`, and `README.md` names completion a later tranche, after hover/definition.
  - When that tranche lands, it is an LSP feature to declare in the `initialize` result — still not an MCP completions candidate.
- **Cite:** [MCP — Completion](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/completion)
- **What you enter** (the exchange shape, for when a surface exists — beckett serves none today):

```json
→ { "method": "completion/complete",
    "params": {
      "ref": { "type": "ref/prompt", "name": "recall" },
      "argument": { "name": "note", "value": "dec" } } }

← { "result": { "completion": {
      "values": ["decisions.md", "december-walk.md"],
      "total": 2, "hasMore": false } } }
```

## 5. Structured-output candidates

- **The finding:**
  - There are no MCP tools, so there is nothing that could declare `outputSchema` or return `structuredContent` today — 0 of 0, vacuously.
  - On its real surface, beckett already returns structured JSON everywhere: every LSP reply in `crates/beckett/src/main.rs` is a `serde_json` value, and the `beckett-core` embedding API returns typed Rust values (`Diagnostic`, `Hover`, `Definition`, `Symbol`). No payload is flattened into prose text.
- **Recommendation:** declare nothing now.
  - If an MCP face is ever commissioned over `beckett-core` (a separate Owner decision — §6 gap 2, not a recommendation of this doc), the candidates below are the shapes it should declare from day one, sketched from the core types so the face does not invent new shapes.
- **Cite:** [MCP — Tools (`outputSchema` / `structuredContent`)](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

- **Candidate 1 — diagnostics** (the `analyze_file` / `publishDiagnostics` shape; the payload every consumer wants first)
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "uri": { "type": "string" }, "diagnostics": { "type": "array", "items": { "type": "object", "properties": { "range": { "type": "object" }, "severity": { "type": "integer" }, "source": { "const": "beckett" }, "message": { "type": "string" } } } } }, "required": ["uri", "diagnostics"] }
```

- **Candidate 2 — hover** (the `nav::hover` result, in the engine's shapes)
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "contents": {}, "range": { "type": "object", "properties": { "start": { "type": "object" }, "end": { "type": "object" } } } } }
```

- **Candidate 3 — definition** (the `nav::definitions` result: always an array of locations)
  - **What you enter:**

```json
"outputSchema": { "type": "array", "items": { "type": "object", "properties": { "uri": { "type": "string" }, "range": { "type": "object" } }, "required": ["uri", "range"] } }
```

- **Candidate 4 — document symbols** (the `document_symbols` result)
  - **What you enter:**

```json
"outputSchema": { "type": "array", "items": { "type": "object", "properties": { "name": { "type": "string" }, "kind": { "type": "integer" }, "range": { "type": "object" }, "selectionRange": { "type": "object" } }, "required": ["name", "kind"] } }
```

- **What stays text: nothing on beckett's surface is text-shaped to begin with.**
  - The one prose payload — hover's markdown documents — is documentation prose by nature; in the sketch above it rides inside the structured `contents` field, which is where LSP already puts it.
  - Error results on the LSP surface are already machine-shaped (`-32601` with a message); an MCP face should keep refusals as `isError` text, as elsewhere in the fleet, rather than spend schema on them.

## 6. Gaps summary — the backlog this doc creates, ordered by value

- **1. Beckett is enrolled as an MCP server; it is not one — and its own discovery record contradicts itself about it.**
  - `/opt/beckett/specs/server.json` is an MCP-registry-schema record whose `description` states the surface "is LSP over stdio, not MCP; the card is a discovery record, not an MCP endpoint declaration".
  - `/opt/beckett/specs/agent-card.json` disagrees with itself: its extension `description` says "This agent's interface is MCP over stdio, not A2A", its two skills are tagged `"mcp"`, and yet its extension `params` say `"implementation": "lsp"`, `"interface": "lsp"`.
  - Consequence, proven live: a client wired from the card's MCP framing sends `server/discover` / `tools/list` and the binary exits rc 1 without answering (§1). The failure looks like a broken server; the server is fine — the record is wrong.
  - Fix: correct the discovery record — one interface statement (LSP over stdio), the `"mcp"` skill tags removed, the registry record's not-MCP wording kept and made the only wording. A gunsmith/card-generation act, not a beckett code change.
- **2. No MCP face exists over `beckett-core` — a named non-gap, recorded so the absence is a decision and not a discovery.**
  - The embedding face already exists in-process (`analyze_project` / `analyze_file` / `document_symbols` / `nav::hover` / `nav::definitions`), and estate tools consume beckett that way and through the theodolite LSP bridge (whose version probe is why `--version` exists).
  - Building a stdio MCP face would be new surface for a hypothetical consumer; under build-ahead it may still be worth commissioning — but it is an Owner commission, not a defect this doc found. §1's draft and §5's sketches are ready if it is commissioned.
- **3. The README's layout paragraph is one tranche behind the binary.**
  - `README.md` describes the binary as "initialize, full-sync didOpen/didChange/didClose with publishDiagnostics, documentSymbol, shutdown/exit" and lists hover/definition among "later tranches".
  - The binary at both `d172b6f` (specs) and `main` already serves hover and definition (the B+1 tranche; its parity evidence is in the same README). A reader trusting the layout paragraph underrates the surface.
  - Fix: one-paragraph README correction, in the same act as any card correction under gap 1.
- **Everything else probed needs no work:**
  - The LSP surface itself — `initialize` capabilities are exactly the methods implemented; unimplemented methods answer `-32601` rather than failing silently; malformed input is skipped, never panicked on (the stated contract in the `main.rs` header, borne out by the MCP probe's clean, if unhelpful, exit).
  - The absence of MCP declarations, annotations, completions, and structured-output declarations — all correct consequences of there being no MCP surface, not omissions.
