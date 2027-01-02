//! End-to-end tests driving `lotype-client` against an in-process `lotype-server` relay.

use std::net::SocketAddr;
use std::time::Duration;

use lotype_client::{ClientCommand, ClientConfig, ClientEvent, SyncHandle, SyncStatus, connect};
use lotype_core::test_support::{build, outline};
use lotype_core::{
    BlockSpec, Content, Document, Expand, MarkSpec, Presence, Role, SYNC_MANIFEST_TAG,
    SYNC_PROTOCOL_VERSION, Schema, SchemaManifest, Version, blocks, p,
};
use lotype_server::{Access, AuthError, Authorizer, DocId, DocStore, router};
use lotype_storage::SqliteStore;

struct Tokens;

impl Authorizer for Tokens {
    async fn authorize(&self, token: &str, _: &DocId) -> Result<Access, AuthError> {
        match token {
            "writer" => Ok(Access::Write),
            "reader" => Ok(Access::Read),
            _ => Err(AuthError),
        }
    }
}

async fn spawn_relay() -> (SocketAddr, SqliteStore) {
    let store = SqliteStore::open(":memory:").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().nest("/docs", router(Tokens, store.clone()));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, store)
}

fn ws_url(addr: SocketAddr, doc: &str) -> String {
    format!("ws://{addr}/docs/{doc}")
}

struct TestClient {
    doc: Document,
    sent: Version,
    presence: Presence,
    handle: SyncHandle,
    negotiated: Option<(Option<u16>, bool)>,
    manifests: Vec<SchemaManifest>,
    statuses: Vec<SyncStatus>,
}

impl TestClient {
    fn start(url: String, token: &str, doc: Document, manifest: Option<SchemaManifest>) -> Self {
        let mut cfg = ClientConfig::new(url, token)
            .with_backoff(Duration::from_millis(20), Duration::from_millis(80));
        if let Some(m) = manifest {
            cfg = cfg.with_manifest(m);
        }
        let sent = doc.version();
        let handle = connect(cfg);
        Self {
            doc,
            sent,
            presence: Presence::new(),
            handle,
            negotiated: None,
            manifests: Vec::new(),
            statuses: Vec::new(),
        }
    }

    fn push(&mut self) {
        let update = self.doc.export_updates(&self.sent).unwrap();
        self.sent = self.doc.version();
        assert!(self.handle.send(ClientCommand::Update(update)));
    }

    async fn step(&mut self) -> ClientEvent {
        let evt = tokio::time::timeout(Duration::from_secs(5), self.handle.events.recv())
            .await
            .expect("client event before timeout")
            .expect("event channel open");
        match &evt {
            ClientEvent::Connected {
                negotiated_protocol,
                schema_manifest,
            } => {
                self.negotiated = Some((*negotiated_protocol, *schema_manifest));
                self.sent = self.doc.version();
                assert!(self.handle.send(ClientCommand::Version(self.sent.clone())));
            }
            ClientEvent::Status(status) => self.statuses.push(status.clone()),
            ClientEvent::ServerVersion(version) => {
                let update = self.doc.export_updates(version).unwrap();
                assert!(self.handle.send(ClientCommand::Update(update)));
            }
            ClientEvent::RemoteUpdate(bytes) => {
                self.doc.import(bytes).unwrap();
                self.sent = self.doc.version();
            }
            ClientEvent::RemotePresence(bytes) => {
                self.presence.apply(bytes).unwrap();
            }
            ClientEvent::RemoteManifest(manifest) => {
                self.doc.merge_foreign_marks(manifest);
                self.manifests.push(manifest.clone());
            }
            ClientEvent::Error(err) => panic!("unexpected client error: {err}"),
        }
        evt
    }

    async fn until(&mut self, mut done: impl FnMut(&Self) -> bool) {
        while !done(self) {
            self.step().await;
        }
    }

    fn text(&self) -> String {
        outline(&self.doc, None)
    }

    async fn close(self) {
        self.handle.disconnect();
        self.handle.join().await;
    }
}

#[tokio::test]
async fn clients_converge_and_exchange_presence() {
    let (addr, store) = spawn_relay().await;
    let url = ws_url(addr, "shared");
    let (doc_a, _) = build(blocks![p!["hello"]]);
    let mut a = TestClient::start(url.clone(), "writer", doc_a, None);
    let mut b = TestClient::start(url, "writer", Document::new(Schema::builtin()), None);

    let initial = a.text();
    tokio::time::timeout(Duration::from_secs(5), async {
        while b.text() != initial {
            tokio::select! {
                _ = a.step() => {}
                _ = b.step() => {}
            }
        }
    })
    .await
    .expect("initial sync timed out");

    let block = b.doc.blocks()[0];
    b.doc.insert_text(block, 5, " world").unwrap();
    b.push();
    let expected = b.text();
    tokio::time::timeout(Duration::from_secs(5), async {
        while a.text() != expected {
            tokio::select! {
                _ = a.step() => {}
                _ = b.step() => {}
            }
        }
    })
    .await
    .expect("edit sync timed out");
    assert_eq!(a.doc.version(), b.doc.version());

    let here = Presence::publish(&a.doc, "Alice", 0x11_2233, None);
    assert!(a.handle.send(ClientCommand::Presence(here)));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !b
            .presence
            .collaborators(&b.doc)
            .iter()
            .any(|p| p.name == "Alice")
        {
            tokio::select! {
                _ = a.step() => {}
                _ = b.step() => {}
            }
        }
    })
    .await
    .expect("presence sync timed out");

    let parts = store.load(&DocId::new("shared")).await.unwrap();
    let mut restored = Document::new(Schema::builtin());
    for part in parts {
        restored.import(&part).unwrap();
    }
    assert_eq!(outline(&restored, None), expected);

    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn negotiates_schema_manifest_and_merges_foreign_marks() {
    let (addr, _) = spawn_relay().await;
    let url = ws_url(addr, "manifest-room");

    let schema_a = Schema::builtin()
        .mark(MarkSpec::new("highlight", Expand::After).with_value())
        .block(BlockSpec::new("diagram", Content::Inline).with_role(Role::Code));
    let doc_a = Document::new(schema_a.clone());
    let manifest_a = SchemaManifest::from_schema(&schema_a);

    let mut a = TestClient::start(url.clone(), "writer", doc_a, Some(manifest_a));
    a.until(|c| c.negotiated == Some((Some(SYNC_PROTOCOL_VERSION), true)))
        .await;

    let schema_b = Schema::builtin();
    let manifest_b = SchemaManifest::from_schema(&schema_b);
    let doc_b = Document::new(schema_b);
    let mut b = TestClient::start(url, "writer", doc_b, Some(manifest_b));

    b.until(|c| !c.manifests.is_empty()).await;
    let received = b.manifests.last().unwrap();
    let diff = b.doc.schema_diff(received);
    assert_eq!(diff.unknown_marks, ["highlight"]);
    assert_eq!(diff.unknown_blocks, ["diagram"]);

    let raw_bytes = received.encode_frame().unwrap();
    assert_eq!(raw_bytes[0], SYNC_MANIFEST_TAG);

    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn reader_with_manifest_stays_connected_and_receives_writer_manifest() {
    let (addr, _) = spawn_relay().await;
    let url = ws_url(addr, "manifest-reader-room");

    let writer_schema =
        Schema::builtin().mark(MarkSpec::new("highlight", Expand::After).with_value());
    let writer_manifest = SchemaManifest::from_schema(&writer_schema);
    let (seed, _) = build(blocks![p!["readable"]]);
    let mut writer = TestClient::start(url.clone(), "writer", seed, Some(writer_manifest));
    writer.until(|c| c.negotiated.is_some()).await;

    let reader_schema = Schema::builtin();
    let reader_manifest = SchemaManifest::from_schema(&reader_schema);
    let mut reader = TestClient::start(
        url,
        "reader",
        Document::new(reader_schema),
        Some(reader_manifest),
    );

    let expected = writer.text();
    tokio::time::timeout(Duration::from_secs(5), async {
        while reader.text() != expected || reader.manifests.is_empty() {
            tokio::select! {
                _ = writer.step() => {}
                _ = reader.step() => {}
            }
        }
    })
    .await
    .expect("reader with manifest should sync without PolicyClosed");
    assert!(!reader.statuses.contains(&SyncStatus::PolicyClosed));
    let diff = reader.doc.schema_diff(reader.manifests.last().unwrap());
    assert_eq!(diff.unknown_marks, ["highlight"]);

    reader.close().await;
    writer.close().await;
}

#[tokio::test]
async fn stops_retrying_on_401_426_and_1008() {
    let (addr, _) = spawn_relay().await;
    let url = ws_url(addr, "auth-check");

    // 401 Unauthorized
    let mut unauth = TestClient::start(
        url.clone(),
        "bad-token",
        Document::new(Schema::builtin()),
        None,
    );
    unauth
        .until(|c| c.statuses.contains(&SyncStatus::Unauthorized))
        .await;
    unauth.handle.join().await;

    // 426 Upgrade Required
    let cfg = ClientConfig::new(url.clone(), "writer").with_protocol_version(99);
    let mut handle = connect(cfg);
    let mut saw_426 = false;
    while let Ok(Some(evt)) =
        tokio::time::timeout(Duration::from_secs(5), handle.events.recv()).await
    {
        if evt == ClientEvent::Status(SyncStatus::UpgradeRequired) {
            saw_426 = true;
            break;
        }
    }
    assert!(
        saw_426,
        "expected UpgradeRequired status for mismatched protocol"
    );
    handle.join().await;

    // 1008 Policy close when reader tries to send an update
    let (seed, _) = build(blocks![p!["read only"]]);
    let mut writer = TestClient::start(url.clone(), "writer", seed, None);
    let mut reader = TestClient::start(url, "reader", Document::new(Schema::builtin()), None);
    let initial = writer.text();
    tokio::time::timeout(Duration::from_secs(5), async {
        while reader.text() != initial {
            tokio::select! {
                _ = writer.step() => {}
                _ = reader.step() => {}
            }
        }
    })
    .await
    .expect("reader initial sync timed out");
    let block = reader.doc.blocks()[0];
    reader.doc.insert_text(block, 0, "nope ").unwrap();
    reader.push();
    reader
        .until(|c| c.statuses.contains(&SyncStatus::PolicyClosed))
        .await;
    reader.handle.join().await;
    writer.close().await;
}

#[tokio::test]
async fn commands_queued_during_backoff_flush_after_reconnect() {
    // Bind and immediately drop a listener to reserve an unused port so the client enters backoff.
    let reserved = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = reserved.local_addr().unwrap();
    drop(reserved);

    let url = ws_url(addr, "queued-room");
    let (doc_a, _) = build(blocks![p!["queued edit"]]);
    let empty_version = Document::new(Schema::builtin()).version();
    let update = doc_a.export_updates(&empty_version).unwrap();
    let presence = Presence::publish(&doc_a, "Queued", 0x44_5566, None);

    let mut a = TestClient::start(
        url.clone(),
        "writer",
        Document::new(Schema::builtin()),
        None,
    );
    // Wait until the first connection attempt fails and the client is in backoff.
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(evt) = a.handle.events.recv().await {
            if matches!(evt, ClientEvent::Status(SyncStatus::Reconnecting { .. })) {
                break;
            }
        }
    })
    .await
    .expect("expected client to enter Reconnecting");

    // Queue Update and Presence while disconnected/backing off.
    assert!(a.handle.send(ClientCommand::Update(update)));
    assert!(a.handle.send(ClientCommand::Presence(presence)));

    // Bring up the relay on the same address.
    let store = SqliteStore::open(":memory:").unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let app = axum::Router::new().nest("/docs", router(Tokens, store));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut b = TestClient::start(url, "reader", Document::new(Schema::builtin()), None);
    let expected = outline(&doc_a, None);
    tokio::time::timeout(Duration::from_secs(5), async {
        while b.text() != expected
            || !b
                .presence
                .collaborators(&b.doc)
                .iter()
                .any(|p| p.name == "Queued")
        {
            tokio::select! {
                evt = a.handle.events.recv() => {
                    if let Some(ClientEvent::Error(_)) = evt {
                        continue;
                    }
                    if let Some(ClientEvent::Connected { .. }) = evt {
                        a.sent = a.doc.version();
                        assert!(a.handle.send(ClientCommand::Version(a.sent.clone())));
                    }
                }
                _ = b.step() => {}
            }
        }
    })
    .await
    .expect("queued commands were not delivered after reconnect");

    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn oversized_update_triggers_error_and_reconnect_without_remote_update() {
    let (addr, _) = spawn_relay().await;
    let url = ws_url(addr, "parts-room");

    let empty_version = Document::new(Schema::builtin()).version();
    let (seed, _) = build(blocks![p![
        "this update is definitely longer than 16 bytes"
    ]]);
    let update = seed.export_updates(&empty_version).unwrap();
    assert!(update.len() > 16);
    let mut writer = TestClient::start(url.clone(), "writer", seed, None);
    writer
        .until(|c| c.statuses.contains(&SyncStatus::Connected))
        .await;
    assert!(writer.handle.send(ClientCommand::Update(update)));

    let cfg = ClientConfig {
        max_update_bytes: 16,
        ..ClientConfig::new(url, "reader")
            .with_backoff(Duration::from_millis(20), Duration::from_millis(200))
    };
    let mut reader = connect(cfg);

    let mut saw_error = false;
    let mut reconnects = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !(saw_error && reconnects.len() >= 2) {
            tokio::select! {
                _ = writer.step() => {}
                evt = reader.events.recv() => match evt.expect("reader event stream open") {
                    ClientEvent::Connected { .. } => {
                        assert!(reader.send(ClientCommand::Version(empty_version.clone())));
                    }
                    ClientEvent::Error(msg) if msg.contains("update receive error") => {
                        saw_error = true;
                    }
                    ClientEvent::Status(SyncStatus::Reconnecting { attempt, delay }) => {
                        reconnects.push((attempt, delay));
                    }
                    ClientEvent::RemoteUpdate(bytes) => {
                        panic!("unexpected corrupt/oversized RemoteUpdate of {} bytes", bytes.len());
                    }
                    _ => {}
                }
            }
        }
    })
    .await
    .expect("expected oversized update error and escalating reconnect backoff");
    assert_eq!(reconnects[0].0, 1);
    assert_eq!(reconnects[1].0, 2);
    assert!(reconnects[1].1 > reconnects[0].1);

    reader.disconnect();
    reader.join().await;
    writer.close().await;
}

#[tokio::test]
async fn disconnect_during_pending_connect_exits_promptly() {
    // Accept TCP connections but never respond to the HTTP upgrade handshake.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _server = tokio::spawn(async move {
        if let Ok((_stream, _)) = listener.accept().await {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });

    let cfg = ClientConfig::new(ws_url(addr, "stalled"), "writer")
        .with_timeouts(Duration::from_secs(30), Duration::from_secs(30));
    let mut handle = connect(cfg);

    // Wait for Connecting before requesting disconnect.
    let evt = tokio::time::timeout(Duration::from_secs(2), handle.events.recv())
        .await
        .expect("expected Connecting status")
        .expect("event stream open");
    assert_eq!(evt, ClientEvent::Status(SyncStatus::Connecting));

    handle.disconnect();
    let saw_disconnected = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(evt) = handle.events.recv().await {
            if evt == ClientEvent::Status(SyncStatus::Disconnected) {
                return true;
            }
        }
        false
    })
    .await
    .expect("disconnect did not cancel pending connect promptly");
    assert!(saw_disconnected);
    tokio::time::timeout(Duration::from_secs(2), handle.join())
        .await
        .expect("task did not exit promptly");
}

#[tokio::test]
async fn dropping_events_receiver_stops_task_even_with_sender_alive() {
    let (addr, _) = spawn_relay().await;
    let url = ws_url(addr, "dropped-events");
    let mut handle = connect(ClientConfig::new(url, "writer"));
    let _sender = handle.sender();
    let mut events =
        std::mem::replace(&mut handle.events, tokio::sync::mpsc::unbounded_channel().1);

    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(evt) = events.recv().await {
            if matches!(evt, ClientEvent::Status(SyncStatus::Connected)) {
                break;
            }
        }
    })
    .await
    .expect("expected client to connect");

    drop(events);
    tokio::time::timeout(Duration::from_secs(2), handle.join())
        .await
        .expect("task should stop promptly after events receiver drops");
}
