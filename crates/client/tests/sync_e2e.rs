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
