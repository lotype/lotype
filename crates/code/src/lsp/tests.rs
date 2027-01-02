use super::*;

#[test]
fn lsp_character_counts_utf16_code_units() {
    assert_eq!(lsp_character("a😀b\nçx", 0, 2), 3);
    assert_eq!(lsp_character("a😀b\nçx", 1, 1), 1);
}

#[cfg(unix)]
fn mock_lsp_config(hover_handler: &str) -> LspServerConfig {
    let script = format!(
        r#"
import json, sys
def read_msg():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line: return None
        s = line.decode('utf-8').strip()
        if not s: break
        if s.lower().startswith('content-length:'):
            length = int(s.split(':', 1)[1].strip())
    return json.loads(sys.stdin.buffer.read(length).decode('utf-8'))
def write_msg(obj):
    data = json.dumps(obj).encode('utf-8')
    sys.stdout.buffer.write(f"Content-Length: {{len(data)}}\r\n\r\n".encode('utf-8') + data)
    sys.stdout.buffer.flush()
while True:
    msg = read_msg()
    if msg is None: break
    method = msg.get('method')
    if method == 'initialize':
        write_msg({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{'capabilities': {{}}}}}})
    elif method == 'textDocument/hover':
{hover_handler}
"#
    );
    LspServerConfig::new("python3", ["-c", &script], "ts", "typescript")
}

#[cfg(unix)]
#[test]
fn server_request_with_colliding_id_is_replied_and_does_not_corrupt_hover() {
    let config = mock_lsp_config(
        "        write_msg({'jsonrpc': '2.0', 'id': msg['id'], 'method': 'window/workDoneProgress/create', 'params': {'token': 't'}})\n\
         \x20       reply = read_msg()\n\
         \x20       if reply is None or reply.get('id') != msg['id'] or 'result' not in reply: sys.exit(2)\n\
         \x20       write_msg({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'contents': {'kind': 'markdown', 'value': '```ts\\nconst answer: 42\\n```'}}})",
    );
    let mut sess = start_session(&config).expect("mock LSP session starts");
    let req = AnalysisRequest {
        language: Some("typescript".into()),
        title: None,
        code: "const answer = 42;".into(),
        queries: vec![crate::QuerySite {
            target_range: 6..12,
            line: 0,
            character: 6,
            symbol: "answer".into(),
        }],
        completions: Vec::new(),
        files: Vec::new(),
        no_errors: false,
        expected_errors: Vec::new(),
    };
    let out =
        query_session(&mut sess, &req, || false).expect("hover succeeds after server request");
    assert_eq!(out.queries, vec![(6..12, "const answer: 42".to_owned())]);
}

#[cfg(unix)]
#[test]
fn lsp_analyzer_queues_many_concurrent_requests_and_recovers_dead_worker() {
    let config = mock_lsp_config(
        "        write_msg({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'contents': {'kind': 'markdown', 'value': '```ts\\nconst fromLsp: number\\n```'}}})",
    );
    let analyzer = LspAnalyzer::new().with_server("typescript", config);
    let make_req = || AnalysisRequest {
        language: Some("typescript".into()),
        title: None,
        code: "const fromLsp = 1;".into(),
        queries: vec![crate::QuerySite {
            target_range: 6..13,
            line: 0,
            character: 6,
            symbol: "fromLsp".into(),
        }],
        completions: Vec::new(),
        files: Vec::new(),
        no_errors: false,
        expected_errors: Vec::new(),
    };
    let block_on = |mut fut: AnalysisFuture| -> CodeAnalysis {
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        loop {
            if let Poll::Ready(res) = fut.as_mut().poll(&mut cx) {
                return res.expect("LSP analysis succeeds");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    let futures: Vec<_> = (0..4).map(|_| analyzer.analyze(make_req())).collect();
    for fut in futures {
        let out = block_on(fut);
        assert_eq!(
            out.queries,
            vec![(6..13, "const fromLsp: number".to_owned())]
        );
    }

    let (dead_tx, dead_rx) = mpsc::sync_channel(1);
    drop(dead_rx);
    analyzer
        .workers
        .lock()
        .unwrap()
        .insert("typescript".into(), dead_tx);
    let recovered = block_on(analyzer.analyze(make_req()));
    assert_eq!(
        recovered.queries,
        vec![(6..13, "const fromLsp: number".to_owned())]
    );
}

#[test]
fn merge_lsp_analysis_replaces_overlapping_builtin_hovers() {
    let mut builtin = CodeAnalysis {
        hovers: vec![
            HoverAnnotation {
                range: 0..3,
                symbol: "foo".into(),
                signature: "foo".into(),
                docs: None,
            },
            HoverAnnotation {
                range: 4..7,
                symbol: "bar".into(),
                signature: "bar".into(),
                docs: None,
            },
            HoverAnnotation {
                range: 10..12,
                symbol: "ok".into(),
                signature: "ok".into(),
                docs: None,
            },
        ],
        ..Default::default()
    };
    let lsp = CodeAnalysis {
        hovers: vec![HoverAnnotation {
            range: 0..7,
            symbol: "foo.bar".into(),
            signature: "(method) bar(): number".into(),
            docs: None,
        }],
        ..Default::default()
    };
    merge_lsp_analysis(&mut builtin, &lsp);
    let symbols: Vec<&str> = builtin.hovers.iter().map(|h| h.symbol.as_str()).collect();
    assert_eq!(symbols, vec!["ok", "foo.bar"]);
}
