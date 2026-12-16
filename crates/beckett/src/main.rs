//! Thin stdio LSP face over `beckett-core` (SPEC §3/§4):
//! initialize/shutdown/exit, full-sync didOpen/didChange with
//! publishDiagnostics, documentSymbol, and - since tranche B+1 -
//! hover and go-to-definition, both delegated to `beckett_core::nav`.
//! Everything else is answered with MethodNotFound until its
//! tranche lands.
//!
//! The server never panics on malformed input: a bad message is
//! skipped, and a document that fails to parse still yields its
//! parse diagnostics.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beckett_core::{NativeDb, Project};
use serde::Deserialize;
use serde_json::{Value, json};

/// Default upper bound on one LSP frame, in bytes. Frames past
/// the bound end the session (the frame is never buffered).
pub const DEFAULT_FRAME_BYTES_MAX: usize = 16 * 1024 * 1024;

/// The server config file's schema
/// (`$XDG_CONFIG_HOME/beckett/beckett.toml`). Beckett's behaviour
/// surface is deliberately small: this is its one compiled-in
/// bound, carried in the file so a deployment can lower it
/// without a rebuild. An absent key keeps the compiled default.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default = "default_frame_bytes_max")]
    frame_bytes_max: usize,
}

fn default_frame_bytes_max() -> usize {
    DEFAULT_FRAME_BYTES_MAX
}

impl Default for FileConfig {
    fn default() -> Self {
        Self {
            frame_bytes_max: DEFAULT_FRAME_BYTES_MAX,
        }
    }
}

/// The default config path for the given homes (pure, for
/// tests): `<config-home>/beckett/beckett.toml`, where the
/// config home is `$XDG_CONFIG_HOME` when set and non-empty,
/// else `$HOME/.config`.
fn config_path(xdg: Option<&str>, home: Option<&str>) -> PathBuf {
    let base = match xdg {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => match home {
            Some(home) => PathBuf::from(home).join(".config"),
            None => PathBuf::from(".config"),
        },
    };
    base.join("beckett").join("beckett.toml")
}

/// Resolve the config file to read, in precedence order:
/// `--config <path>` flag, else `$BECKETT_CONFIG`, else the
/// default XDG path when that file exists. An explicitly named
/// file (flag or env) is required to exist and parse; a missing
/// default file is not an error (compiled defaults apply).
fn load_config(args: &[String]) -> Result<FileConfig, String> {
    let mut explicit: Option<PathBuf> = None;
    let mut argv = args.iter();
    while let Some(arg) = argv.next() {
        if arg == "--config" {
            let value = argv
                .next()
                .ok_or_else(|| "--config needs a path value".to_string())?;
            explicit = Some(PathBuf::from(value));
        }
    }
    if explicit.is_none()
        && let Ok(value) = std::env::var("BECKETT_CONFIG")
        && !value.is_empty()
    {
        explicit = Some(PathBuf::from(value));
    }
    let (path, required) = match explicit {
        Some(path) => (path, true),
        None => {
            let xdg = std::env::var("XDG_CONFIG_HOME").ok();
            let home = std::env::var("HOME").ok();
            (config_path(xdg.as_deref(), home.as_deref()), false)
        }
    };
    if !path.is_file() {
        if required {
            return Err(format!("config file not found: {}", path.display()));
        }
        return Ok(FileConfig::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    toml::from_str(&text)
        .map_err(|e| format!("config {} does not parse: {e}", path.display()))
}

struct Server {
    root: Option<PathBuf>,
    open_docs: HashMap<String, String>,
    shutdown: bool,
    out: std::io::Stdout,
}

fn main() -> ExitCode {
    // The theodolite bridge requires a version probe on every server
    // stanza; answer it before the LSP loop starts.
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("beckett {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match load_config(&args) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("beckett: {message}");
            return ExitCode::from(2);
        }
    };
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut server = Server {
        root: None,
        open_docs: HashMap::new(),
        shutdown: false,
        out: std::io::stdout(),
    };
    while let Some(body) = read_message(&mut reader, config.frame_bytes_max) {
        let Ok(msg) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        if server.handle(&msg) {
            break;
        }
    }
    if server.shutdown {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Read one LSP frame. Returns None at EOF, or when the frame
/// exceeds `frame_bytes_max`.
fn read_message(reader: &mut impl BufRead, frame_bytes_max: usize) -> Option<String> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            content_length = value.trim().parse().ok();
        }
    }
    let len = content_length?;
    if len > frame_bytes_max {
        return None;
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

impl Server {
    /// Returns true when the server should exit.
    fn handle(&mut self, msg: &Value) -> bool {
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        match method {
            "initialize" => {
                if let Some(params) = msg.get("params") {
                    self.root = root_from_params(params);
                }
                self.respond(
                    id,
                    json!({
                        "capabilities": {
                            "textDocumentSync": 1,
                            "documentSymbolProvider": true,
                            "hoverProvider": true,
                            "definitionProvider": true
                        },
                        "serverInfo": { "name": "beckett", "version": "0.1.0" }
                    }),
                );
            }
            "initialized" => {}
            "shutdown" => {
                self.shutdown = true;
                self.respond(id, Value::Null);
            }
            "exit" => return true,
            "textDocument/didOpen" => {
                if let Some((uri, text)) = text_document_text(msg, "textDocument") {
                    self.open_docs.insert(uri, text);
                    self.publish_all();
                }
            }
            "textDocument/didChange" => {
                if let Some(uri) = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|u| u.as_str())
                    && let Some(text) = msg
                        .pointer("/params/contentChanges/0/text")
                        .and_then(|t| t.as_str())
                {
                    self.open_docs.insert(uri.to_string(), text.to_string());
                    self.publish_all();
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|u| u.as_str())
                {
                    self.open_docs.remove(uri);
                    self.notify(
                        "textDocument/publishDiagnostics",
                        json!({ "uri": uri, "diagnostics": [] }),
                    );
                }
            }
            "textDocument/hover" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let (line, character) = position_of(msg);
                let result = self.hover_for(&uri, line, character);
                self.respond(id, result);
            }
            "textDocument/definition" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let (line, character) = position_of(msg);
                let result = self.definition_for(&uri, line, character);
                self.respond(id, result);
            }
            "textDocument/documentSymbol" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let symbols = self.symbols_for(&uri);
                self.respond(id, json!(symbols));
            }
            _ => {
                if id.is_some() {
                    self.respond_error(id, -32601, "method not found");
                }
            }
        }
        false
    }

    fn respond(&mut self, id: Option<Value>, result: Value) {
        let Some(id) = id else { return };
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn respond_error(&mut self, id: Option<Value>, code: i64, message: &str) {
        let Some(id) = id else { return };
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }));
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn send(&mut self, value: Value) {
        let body = value.to_string();
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = self.out.flush();
    }

    /// Build the project for the current root, overlaying open
    /// buffers on the on-disk sources.
    fn build_project(&self) -> Option<(Project, PathBuf)> {
        let root = self.root.clone()?;
        let mut project = Project::from_dir(NativeDb::bundled().clone(), &root).ok()?;
        if self.open_docs.is_empty() {
            return Some((project, root));
        }
        let mut sources: Vec<(PathBuf, String)> = project
            .files()
            .iter()
            .map(|f| (f.path.clone(), f.text.clone()))
            .collect();
        for (uri, text) in &self.open_docs {
            if let Some(path) = uri_to_path(uri) {
                if let Some(slot) = sources.iter_mut().find(|(p, _)| *p == path) {
                    slot.1 = text.clone();
                } else if path.starts_with(&root) {
                    sources.push((path, text.clone()));
                }
            }
        }
        let godot = std::fs::read_to_string(root.join("project.godot")).ok();
        project = Project::from_sources(NativeDb::bundled().clone(), sources, godot.as_deref());
        Some((project, root))
    }

    /// Hover for a position, in the engine's shapes: one markdown
    /// document (with a zero-width range at the request position),
    /// an array of documents for multi-candidate answers, an empty
    /// `contents` for an unresolved identifier, null for a
    /// non-symbol position.
    fn hover_for(&self, uri: &str, line: u32, character: u32) -> Value {
        let Some((project, root)) = self.build_project() else {
            return Value::Null;
        };
        let Some(path) = uri_to_path(uri) else {
            return Value::Null;
        };
        let Some(file) = project.file(&path) else {
            return Value::Null;
        };
        let offset = file.line_index.offset(line, character);
        match beckett_core::nav::hover(&project, &root, &path, offset) {
            None => Value::Null,
            Some(beckett_core::Hover::Empty) => json!({ "contents": [] }),
            Some(beckett_core::Hover::Documents(docs)) if docs.len() == 1 => json!({
                "contents": { "kind": "markdown", "value": docs.into_iter().next() },
                "range": {
                    "start": { "line": line, "character": character },
                    "end": { "line": line, "character": character }
                }
            }),
            Some(beckett_core::Hover::Documents(docs)) => json!({ "contents": docs }),
        }
    }

    /// Definition locations for a position: always an array (empty
    /// when the symbol has no script definition).
    fn definition_for(&self, uri: &str, line: u32, character: u32) -> Value {
        let Some((project, _root)) = self.build_project() else {
            return json!([]);
        };
        let Some(path) = uri_to_path(uri) else {
            return json!([]);
        };
        let Some(file) = project.file(&path) else {
            return json!([]);
        };
        let offset = file.line_index.offset(line, character);
        let defs = beckett_core::nav::definitions(&project, &path, offset);
        let locations: Vec<Value> = defs
            .iter()
            .filter_map(|d| {
                let target = project.file(&d.path)?;
                let (sl, sc) = target.line_index.position(d.range.start);
                let (el, ec) = target.line_index.position(d.range.end);
                Some(json!({
                    "uri": format!("file://{}", d.path.display()),
                    "range": {
                        "start": { "line": sl, "character": sc },
                        "end": { "line": el, "character": ec }
                    }
                }))
            })
            .collect();
        json!(locations)
    }

    fn publish_all(&mut self) {
        let uris: Vec<String> = self.open_docs.keys().cloned().collect();
        let Some((project, _root)) = self.build_project() else {
            return;
        };
        for uri in uris {
            let Some(path) = uri_to_path(&uri) else {
                continue;
            };
            let diagnostics = match project.file(&path) {
                Some(file) => {
                    let diags = beckett_core::analyze_file(&project, file);
                    diags
                        .iter()
                        .map(|d| {
                            let (sl, sc) = file.line_index.position(d.span.start);
                            let (el, ec) = file.line_index.position(d.span.end);
                            json!({
                                "range": {
                                    "start": { "line": sl, "character": sc },
                                    "end": { "line": el, "character": ec }
                                },
                                "severity": d.severity as u32,
                                "source": "beckett",
                                "message": d.message
                            })
                        })
                        .collect::<Vec<_>>()
                }
                None => Vec::new(),
            };
            self.notify(
                "textDocument/publishDiagnostics",
                json!({ "uri": uri, "diagnostics": diagnostics }),
            );
        }
    }

    fn symbols_for(&self, uri: &str) -> Vec<Value> {
        let Some(path) = uri_to_path(uri) else {
            return Vec::new();
        };
        let Some((project, _)) = self.build_project() else {
            return Vec::new();
        };
        let Some(file) = project.file(&path) else {
            return Vec::new();
        };
        let symbols = beckett_core::document_symbols(&project, &path);
        symbols.iter().map(|s| symbol_json(s, file)).collect()
    }
}

fn symbol_json(s: &beckett_core::Symbol, file: &beckett_core::FileUnit) -> Value {
    let range = |span: beckett_core::Span| {
        let (sl, sc) = file.line_index.position(span.start);
        let (el, ec) = file.line_index.position(span.end);
        json!({
            "start": { "line": sl, "character": sc },
            "end": { "line": el, "character": ec }
        })
    };
    json!({
        "name": s.name,
        "kind": s.kind,
        "range": range(s.range),
        "selectionRange": range(s.selection_range),
        "children": s.children.iter().map(|c| symbol_json(c, file)).collect::<Vec<_>>()
    })
}

fn text_document_text(msg: &Value, key: &str) -> Option<(String, String)> {
    let doc = msg.pointer(&format!("/params/{key}"))?;
    let uri = doc.get("uri")?.as_str()?.to_string();
    let text = doc.get("text")?.as_str()?.to_string();
    Some((uri, text))
}

fn root_from_params(params: &Value) -> Option<PathBuf> {
    if let Some(uri) = params.get("rootUri").and_then(|u| u.as_str())
        && let Some(p) = uri_to_path(uri)
    {
        return Some(p);
    }
    if let Some(path) = params.get("rootPath").and_then(|u| u.as_str()) {
        return Some(PathBuf::from(path));
    }
    if let Some(uri) = params
        .pointer("/workspaceFolders/0/uri")
        .and_then(|u| u.as_str())
    {
        return uri_to_path(uri);
    }
    None
}

/// Convert a `file://` URI to a path (minimal percent-decoding).
/// The (line, character) of a textDocument position request.
fn position_of(msg: &Value) -> (u32, u32) {
    let line = msg
        .pointer("/params/position/line")
        .and_then(|l| l.as_u64())
        .unwrap_or(0) as u32;
    let character = msg
        .pointer("/params/position/character")
        .and_then(|c| c.as_u64())
        .unwrap_or(0) as u32;
    (line, character)
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut out = String::with_capacity(rest.len());
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let byte = u8::from_str_radix(hex, 16).ok()?;
            out.push(byte as char);
            i += 3;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    Some(PathBuf::from(out))
}

/// The project root for a file: nearest ancestor holding
/// `project.godot`. (Kept for the per-document fallback path.)
#[allow(dead_code)]
fn project_root_for(path: &Path) -> Option<PathBuf> {
    let mut cur = path.parent()?;
    loop {
        if cur.join("project.godot").exists() {
            return Some(cur.to_path_buf());
        }
        cur = cur.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_path_prefers_xdg_home() {
        assert_eq!(
            config_path(Some("/xdg"), Some("/home/u")),
            PathBuf::from("/xdg/beckett/beckett.toml")
        );
    }

    #[test]
    fn config_path_falls_back_to_home_config() {
        let want = PathBuf::from("/home/u/.config/beckett/beckett.toml");
        assert_eq!(config_path(None, Some("/home/u")), want);
        assert_eq!(config_path(Some(""), Some("/home/u")), want);
    }

    #[test]
    fn missing_default_file_yields_compiled_default() {
        let cfg = load_config(&[]).expect("no explicit config in this env");
        assert_eq!(cfg.frame_bytes_max, DEFAULT_FRAME_BYTES_MAX);
    }
}
