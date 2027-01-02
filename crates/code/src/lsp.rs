//! Language Server Protocol (`stdio` JSON-RPC 2.0) bridge implementing [`CodeAnalyzer`].
//!
//! Spawns configured language servers (such as `typescript-language-server --stdio`,
//! `vtsls --stdio`, `deno lsp`, or `rust-analyzer`) on a background thread and merges
//! their hover/completion results with [`BuiltInAnalyzer`] fallback.

mod protocol;
mod transport;

use std::collections::HashMap;
use std::future::Future;
use std::io::BufReader;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::analyzer::{
    AnalysisFuture, AnalysisRequest, CodeAnalysis, CodeAnalyzer, CompletionItem, CompletionKind,
    HoverAnnotation,
};
use crate::infer::BuiltInAnalyzer;
use crate::languages::canonical_language;
use protocol::{
    IncomingFrame, classify_frame, create_private_workspace, extract_hover, path_to_file_uri,
    read_msg, sanitize_path_token, write_private_file,
};
use transport::StdinWriter;

const LSP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const LSP_QUEUE_CAPACITY: usize = 32;
const LSP_RESTART_INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const LSP_RESTART_MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Command-line configuration for launching a stdio LSP server for a language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerConfig {
    /// Executable name or path (e.g. `"typescript-language-server"` or `"rust-analyzer"`).
    pub program: String,
    /// Arguments passed to the executable (e.g. `["--stdio"]`).
    pub args: Vec<String>,
    /// File extension used for temporary virtual documents (e.g. `"ts"` or `"rs"`).
    pub extension: String,
    /// LSP `languageId` string (e.g. `"typescript"` or `"rust"`).
    pub language_id: String,
}

impl LspServerConfig {
    /// Creates a new stdio LSP server configuration.
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
        extension: impl Into<String>,
        language_id: impl Into<String>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            extension: extension.into(),
            language_id: language_id.into(),
        }
    }

    /// Standard `typescript-language-server --stdio` configuration.
    pub fn typescript_stdio() -> Self {
        Self::new(
            "typescript-language-server",
            ["--stdio"],
            "ts",
            "typescript",
        )
    }

    /// Standard `deno lsp` configuration for TypeScript/JavaScript snippets.
    pub fn deno_lsp() -> Self {
        Self::new("deno", ["lsp"], "ts", "typescript")
    }

    /// Standard `rust-analyzer` configuration.
    pub fn rust_analyzer() -> Self {
        Self::new("rust-analyzer", Vec::<String>::new(), "rs", "rust")
    }
}

type ReplySlot = Arc<Mutex<(Option<Result<CodeAnalysis, String>>, Option<Waker>)>>;

struct ReplyFuture {
    slot: ReplySlot,
}

impl Future for ReplyFuture {
    type Output = Result<CodeAnalysis, String>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(res) = guard.0.take() {
            Poll::Ready(res)
        } else {
            guard.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// Multi-language stdio LSP [`CodeAnalyzer`] with [`BuiltInAnalyzer`] fallback.
pub struct LspAnalyzer {
    configs: HashMap<String, LspServerConfig>,
    workers: Mutex<HashMap<String, mpsc::SyncSender<(AnalysisRequest, ReplySlot)>>>,
}

impl Default for LspAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl LspAnalyzer {
    /// Creates an empty LSP analyzer with [`BuiltInAnalyzer`] fallback.
    pub fn new() -> Self {
        Self {
            configs: HashMap::new(),
            workers: Mutex::new(HashMap::new()),
        }
    }

    /// Registers an [`LspServerConfig`] for a canonical language name (such as `"typescript"` or `"rust"`).
    pub fn with_server(mut self, language: &str, config: LspServerConfig) -> Self {
        self.configs.insert(canonical_language(language), config);
        self
    }
}

impl CodeAnalyzer for LspAnalyzer {
    fn analyze(&self, request: AnalysisRequest) -> AnalysisFuture {
        let canonical = request
            .language
            .as_deref()
            .map(canonical_language)
            .unwrap_or_else(|| "text".to_owned());
        let Some(config) = self.configs.get(&canonical).cloned() else {
            return BuiltInAnalyzer.analyze(request);
        };

        let slot: ReplySlot = Arc::new(Mutex::new((None, None)));
        let mut guard = self
            .workers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pending = (request, slot.clone());
        if let Some(tx) = guard.get(&canonical) {
            match tx.try_send(pending) {
                Ok(()) => return Box::pin(ReplyFuture { slot }),
                Err(mpsc::TrySendError::Full((req, _))) => {
                    return BuiltInAnalyzer.analyze(req);
                }
                Err(mpsc::TrySendError::Disconnected(returned)) => {
                    pending = returned;
                    guard.remove(&canonical);
                }
            }
        }
        let (tx, rx) = mpsc::sync_channel::<(AnalysisRequest, ReplySlot)>(LSP_QUEUE_CAPACITY);
        std::thread::spawn(move || run_lsp_worker(config, rx));
        guard.insert(canonical.clone(), tx.clone());
        match tx.try_send(pending) {
            Ok(()) => Box::pin(ReplyFuture { slot }),
            Err(mpsc::TrySendError::Full((req, _))) => BuiltInAnalyzer.analyze(req),
            Err(mpsc::TrySendError::Disconnected((req, _))) => {
                guard.remove(&canonical);
                BuiltInAnalyzer.analyze(req)
            }
        }
    }
}

struct LspSession {
    child: Child,
    stdin: StdinWriter,
    responses: mpsc::Receiver<Result<Value, String>>,
    workspace: PathBuf,
    next_id: i64,
    doc_version: i64,
    opened: bool,
    config: LspServerConfig,
}

impl Drop for LspSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.workspace);
    }
}

fn run_lsp_worker(config: LspServerConfig, rx: mpsc::Receiver<(AnalysisRequest, ReplySlot)>) {
    let mut session: Option<LspSession> = None;
    let mut restart_after: Option<Instant> = None;
    let mut restart_failures: u32 = 0;
    while let Ok((request, slot)) = rx.recv() {
        if Arc::strong_count(&slot) == 1 {
            continue;
        }
        let mut analysis = BuiltInAnalyzer::analyze_sync(&request);
        if session.is_none() && restart_after.is_none_or(|t| Instant::now() >= t) {
            match start_session(&config) {
                Ok(sess) => {
                    session = Some(sess);
                    restart_after = None;
                    restart_failures = 0;
                }
                Err(_) => {
                    restart_failures = restart_failures.saturating_add(1);
                    let shift = (restart_failures - 1).min(5);
                    let delay = LSP_RESTART_INITIAL_BACKOFF
                        .saturating_mul(1u32 << shift)
                        .min(LSP_RESTART_MAX_BACKOFF);
                    restart_after = Some(Instant::now() + delay);
                }
            }
        }
        let lsp_result = session
            .as_mut()
            .map(|sess| query_session(sess, &request, || Arc::strong_count(&slot) == 1));
        if Arc::strong_count(&slot) == 1 {
            if matches!(lsp_result, Some(Err(_))) {
                session = None;
            }
            continue;
        }
        if let Some(Ok(lsp_out)) = lsp_result.as_ref() {
            merge_lsp_analysis(&mut analysis, lsp_out);
        } else if lsp_result.is_some() {
            session = None;
        }
        let mut guard = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.0 = Some(Ok(analysis));
        if let Some(waker) = guard.1.take() {
            waker.wake();
        }
    }
}

fn merge_lsp_analysis(analysis: &mut CodeAnalysis, lsp_out: &CodeAnalysis) {
    for (range, sig) in &lsp_out.queries {
        if let Some(existing) = analysis.queries.iter_mut().find(|(r, _)| *r == *range) {
            existing.1 = sig.clone();
        } else {
            analysis.queries.push((range.clone(), sig.clone()));
        }
    }
    for (offset, items) in &lsp_out.completions {
        if !items.is_empty() {
            analysis.completions.retain(|(o, _)| o != offset);
            analysis.completions.push((*offset, items.clone()));
        }
    }
    for hover in &lsp_out.hovers {
        analysis.hovers.retain(|h| {
            !(h.range == hover.range
                || (h.range.start < hover.range.end && hover.range.start < h.range.end))
        });
        analysis.hovers.push(hover.clone());
    }
}

fn start_session(config: &LspServerConfig) -> Result<LspSession, String> {
    let workspace = create_private_workspace(&config.language_id)?;
    let mut child = match Command::new(&config.program)
        .args(&config.args)
        .current_dir(&workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&workspace);
            return Err(err.to_string());
        }
    };
    let stdin = StdinWriter::spawn(child.stdin.take().ok_or("missing stdin")?);
    let stdout = child.stdout.take().ok_or("missing stdout")?;
    let (response_tx, responses) = mpsc::channel();
    let reply_stdin = stdin.clone();
    std::thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        loop {
            match read_msg(&mut stdout) {
                Ok(message) => match classify_frame(message) {
                    IncomingFrame::Response(resp) => {
                        if response_tx.send(Ok(resp)).is_err() {
                            break;
                        }
                    }
                    IncomingFrame::ServerRequest { id } => {
                        reply_stdin.try_reply(id);
                    }
                    IncomingFrame::Notification => {}
                },
                Err(error) => {
                    let _ = response_tx.send(Err(error));
                    break;
                }
            }
        }
    });
    let mut sess = LspSession {
        child,
        stdin,
        responses,
        workspace,
        next_id: 1,
        doc_version: 0,
        opened: false,
        config: config.clone(),
    };
    let root_uri = path_to_file_uri(&sess.workspace);
    let init = sess.request(
        "initialize",
        json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "capabilities": {
                "textDocument": {
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "completion": { "completionItem": { "snippetSupport": false } }
                }
            }
        }),
    )?;
    if let RpcOutcome::RpcError(err) = init {
        return Err(err);
    }
    sess.notify("initialized", json!({}))?;
    Ok(sess)
}

enum RpcOutcome {
    Ok(Value),
    RpcError(String),
}

fn query_session(
    sess: &mut LspSession,
    req: &AnalysisRequest,
    cancelled: impl Fn() -> bool,
) -> Result<CodeAnalysis, String> {
    let ext = sanitize_path_token(&sess.config.extension, "txt");
    let filename = format!("snippet.{ext}");
    let path = sess.workspace.join(&filename);
    write_private_file(&path, &req.code)?;
    let uri = path_to_file_uri(&path);
    sess.doc_version += 1;
    if !sess.opened {
        sess.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": sess.config.language_id,
                    "version": sess.doc_version,
                    "text": req.code,
                }
            }),
        )?;
        sess.opened = true;
    } else {
        sess.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": sess.doc_version },
                "contentChanges": [{ "text": req.code }]
            }),
        )?;
    }

    let mut out = CodeAnalysis::default();
    for query in &req.queries {
        if cancelled() {
            return Ok(out);
        }
        let RpcOutcome::Ok(resp) = sess.request(
            "textDocument/hover",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": query.line, "character": lsp_character(&req.code, query.line, query.character) }
            }),
        )?
        else {
            continue;
        };
        if let Some((sig, docs)) = extract_hover(&resp) {
            out.queries.push((query.target_range.clone(), sig.clone()));
            out.hovers.push(HoverAnnotation {
                range: query.target_range.clone(),
                symbol: query.symbol.clone(),
                signature: sig,
                docs,
            });
        }
    }

    for comp in &req.completions {
        if cancelled() {
            return Ok(out);
        }
        let RpcOutcome::Ok(resp) = sess.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": comp.line, "character": lsp_character(&req.code, comp.line, comp.character) }
            }),
        )?
        else {
            continue;
        };
        let items = extract_completions(&resp, &comp.prefix);
        if !items.is_empty() {
            out.completions.push((comp.offset, items));
        }
    }
    Ok(out)
}

impl LspSession {
    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.send(&msg)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<RpcOutcome, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(&msg)?;
        let deadline = Instant::now() + LSP_RESPONSE_TIMEOUT;
        for _ in 0..64 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("LSP response timed out".to_owned());
            }
            let incoming =
                self.responses
                    .recv_timeout(remaining)
                    .map_err(|error| match error {
                        mpsc::RecvTimeoutError::Timeout => "LSP response timed out".to_owned(),
                        mpsc::RecvTimeoutError::Disconnected => {
                            "LSP response stream closed".to_owned()
                        }
                    })??;
            if incoming.get("method").is_none()
                && incoming.get("id").and_then(Value::as_i64) == Some(id)
            {
                if let Some(error) = incoming.get("error") {
                    return Ok(RpcOutcome::RpcError(format!("LSP request failed: {error}")));
                }
                return Ok(RpcOutcome::Ok(
                    incoming.get("result").cloned().unwrap_or(Value::Null),
                ));
            }
        }
        Err("LSP response limit exceeded".into())
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        self.stdin.send_timed(msg, LSP_RESPONSE_TIMEOUT)
    }
}

fn lsp_character(code: &str, line: usize, character: usize) -> usize {
    let raw = code.split('\n').nth(line).unwrap_or_default();
    raw.strip_suffix('\r')
        .unwrap_or(raw)
        .chars()
        .take(character)
        .map(char::len_utf16)
        .sum()
}

fn extract_completions(result: &Value, prefix: &str) -> Vec<CompletionItem> {
    let arr = result
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| result.as_array());
    let Some(arr) = arr else {
        return Vec::new();
    };
    let mut items: Vec<CompletionItem> = arr
        .iter()
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_owned();
            if !label.starts_with(prefix) {
                return None;
            }
            let kind = match item.get("kind").and_then(Value::as_u64).unwrap_or(0) {
                2 | 3 => CompletionKind::Function,
                5 | 10 => CompletionKind::Property,
                6 | 21 => CompletionKind::Variable,
                7 | 8 | 22 => CompletionKind::Type,
                14 => CompletionKind::Keyword,
                _ => CompletionKind::Property,
            };
            let detail = item
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(CompletionItem {
                label,
                kind,
                detail,
            })
        })
        .collect();
    items.truncate(8);
    items
}

#[cfg(test)]
mod tests;
