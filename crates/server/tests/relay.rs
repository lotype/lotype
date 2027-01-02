//! The relay with clients that do as they should, and some that do not.

mod support;

use futures_util::SinkExt;
use lotype_core::test_support::build;
use lotype_core::{Pos, Presence, Selection, SyncMessage, blocks, p};
use support::{POLICY, Peer, UNSUPPORTED, empty, relay, request, store, stored};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Error, Message};

#[tokio::test]
async fn clients_end_with_the_same_document_and_the_store_has_it() {
    let store = store();
    let address = relay(store.clone()).await;
    let (doc, _) = build(blocks![p!["from a"]]);
    let mut a = Peer::connect(address, "writer", doc).await;
    let mut b = Peer::connect(address, "writer", empty()).await;
    // The relay asks a for what it has, and passes it on to b.
    let text = a.text();
    b.until(|b| b.text() == text).await;

    let block = b.doc.blocks()[0];
    b.doc.insert_text(block, 6, ", and from b").unwrap();
    b.push().await;
    let text = b.text();
    a.until(|a| a.text() == text).await;
    assert_eq!(a.doc.version(), b.doc.version());

    assert_eq!(stored(&store).await, text);
}

#[tokio::test]
async fn a_relay_started_again_has_the_document_from_the_store() {
    let store = store();
    let address = relay(store.clone()).await;
    let (doc, _) = build(blocks![p!["kept"]]);
    let mut a = Peer::connect(address, "writer", doc).await;
    a.settle().await;

    let mut late = Peer::connect(relay(store).await, "writer", empty()).await;
    let text = a.text();
    late.until(|late| late.text() == text).await;
}

#[tokio::test]
async fn a_reader_gets_changes_and_may_send_none() {
    let store = store();
    let address = relay(store.clone()).await;
    let (doc, _) = build(blocks![p!["read me"]]);
    let mut writer = Peer::connect(address, "writer", doc).await;
    writer.settle().await;

    let mut reader = Peer::connect(address, "reader", empty()).await;
    let text = writer.text();
    reader.until(|reader| reader.text() == text).await;
    let block = writer.doc.blocks()[0];
    writer.doc.insert_text(block, 0, "now ").unwrap();
    writer.push().await;
    let text = writer.text();
    reader.until(|reader| reader.text() == text).await;
    // It is not asked for what it has, and is closed when it sends some.
    assert!(reader.asked.is_empty());

    reader.doc.insert_text(block, 0, "not ").unwrap();
    reader.push().await;
    assert_eq!(reader.closed().await, Some(POLICY));
    writer.settle().await;
    assert_eq!(writer.text(), text);
    assert_eq!(stored(&store).await, text);
}

#[tokio::test]
async fn no_token_and_one_that_is_not_known_are_refused() {
    let address = relay(store()).await;
    for token in [None, Some("stranger")] {
        match connect_async(request(address, token)).await {
            Err(Error::Http(response)) => assert_eq!(response.status(), 401),
            other => panic!("connected, or failed otherwise: {other:?}"),
        }
    }
}

fn names(peer: &Peer) -> Vec<String> {
    let all = peer.presence.collaborators(&peer.doc);
    all.into_iter().map(|one| one.name).collect()
}

#[tokio::test]
async fn presence_reaches_those_there_and_those_who_come() {
    let address = relay(store()).await;
    let mut ann = Peer::connect(address, "reader", empty()).await;
    let mut ben = Peer::connect(address, "writer", empty()).await;
    let here = Presence::publish(&ann.doc, "Ann", 0x33_66ff, None);
    ann.send(SyncMessage::Presence(here)).await;

    ben.until(|ben| names(ben) == ["Ann"]).await;
    let mut late = Peer::connect(address, "reader", empty()).await;
    late.until(|late| names(late) == ["Ann"]).await;

    ann.send(SyncMessage::Presence(Presence::leave(&ann.doc)))
        .await;
    ben.until(|ben| names(ben).is_empty()).await;
    // And one that goes without a word is gone as soon.
    let here = Presence::publish(&late.doc, "Late", 0, None);
    late.send(SyncMessage::Presence(here)).await;
    ben.until(|ben| names(ben) == ["Late"]).await;
    drop(late);
    ben.until(|ben| names(ben).is_empty()).await;
}

#[tokio::test]
async fn an_ai_cursor_reaches_other_clients_without_changing_the_document() {
    let store = store();
    let address = relay(store.clone()).await;
    let (doc, _) = build(blocks![p!["first"], p!["second"]]);
    let first = doc.blocks()[0];
    let second = doc.blocks()[1];
    let selection = Selection::caret(Pos::new(first, 2));
    let mut andi = Peer::connect(address, "writer", doc).await;
    andi.settle().await;
    let mut rara = Peer::connect(address, "reader", empty()).await;
    let original = andi.text();
    rara.until(|peer| peer.text() == original).await;
    for anchor in [Some(first), Some(second), None] {
        let state = Presence::publish_with_ai(&andi.doc, "Andi", 0, Some(&selection), anchor);
        andi.send(SyncMessage::Presence(state)).await;
        rara.until(|peer| {
            let seen = peer.presence.collaborators(&peer.doc);
            seen.first().is_some_and(|andi| andi.ai_block == anchor)
        })
        .await;
        let seen = rara.presence.collaborators(&rara.doc);
        assert_eq!(seen[0].selection.as_ref(), Some(&selection));
        assert_eq!(rara.text(), original);
    }
    assert_eq!(stored(&store).await, original);
}

#[tokio::test]
async fn no_client_speaks_for_another() {
    let address = relay(store()).await;
    let mut ann = Peer::connect(address, "writer", empty()).await;
    let mut mallory = Peer::connect(address, "reader", empty()).await;
    let mut ben = Peer::connect(address, "writer", empty()).await;
    let here = Presence::publish(&ann.doc, "Ann", 0, None);
    ann.send(SyncMessage::Presence(here)).await;
    ben.until(|ben| names(ben) == ["Ann"]).await;

    // As Ann's peer, another name for her and then her leaving.
    let forged = Presence::publish(&ann.doc, "Not Ann", 0, None);
    mallory.send(SyncMessage::Presence(forged)).await;
    ben.until(|ben| names(ben).len() == 2).await;
    assert_eq!(names(&ben), ["Ann", "Not Ann"]);
    mallory
        .send(SyncMessage::Presence(Presence::leave(&ann.doc)))
        .await;
    ben.until(|ben| names(ben) == ["Ann"]).await;
}

#[tokio::test]
async fn updates_sent_out_of_order_reach_everyone_and_the_store() {
    let store = store();
    let address = relay(store.clone()).await;
    let (doc, _) = build(blocks![p!["base"]]);
    let mut writer = Peer::connect(address, "writer", doc).await;
    writer.settle().await;
    let mut reader = Peer::connect(address, "reader", empty()).await;

    let block = writer.doc.blocks()[0];
    let before = writer.doc.version();
    writer.doc.insert_text(block, 4, " one").unwrap();
    let first = writer.doc.export_updates(&before).unwrap();
    let before = writer.doc.version();
    writer.doc.insert_text(block, 8, " two").unwrap();
    let second = writer.doc.export_updates(&before).unwrap();
    writer.send(SyncMessage::Update(second)).await;
    writer.send(SyncMessage::Update(first)).await;
    writer.sent = writer.doc.version();

    let text = writer.text();
    reader.until(|reader| reader.text() == text).await;
    assert_eq!(stored(&store).await, text);
}

#[tokio::test]
async fn what_is_no_message_closes_the_client() {
    let address = relay(store()).await;
    let bad = [
        (Message::Binary(vec![9, 9].into()), POLICY),
        (Message::Binary(Vec::new().into()), POLICY),
        (Message::Text("hello".into()), UNSUPPORTED),
        (
            Message::Binary(SyncMessage::Update(b"no update".to_vec()).encode().into()),
            POLICY,
        ),
        (
            Message::Binary(SyncMessage::Presence(vec![0xff; 9]).encode().into()),
            POLICY,
        ),
        (
            Message::Binary(SyncMessage::Presence(vec![0; 5000]).encode().into()),
            POLICY,
        ),
    ];
    for (message, code) in bad {
        let mut peer = Peer::connect(address, "writer", empty()).await;
        peer.socket.send(message).await.unwrap();
        assert_eq!(peer.closed().await, Some(code));
    }
}

#[tokio::test]
async fn a_large_document_comes_and_goes_in_parts() {
    let store = store();
    let address = relay(store.clone()).await;
    // More than two messages' worth, as the relay cuts them.
    let line = "lorem ipsum dolor sit amet ".repeat(40);
    let text: String = (0..2_400).map(|at| format!("{at} {line}\n\n")).collect();
    let mut doc = empty();
    doc.insert_markdown(None, 0, &text).unwrap();
    let mut writer = Peer::connect(address, "writer", empty()).await;
    writer.doc = doc;
    // The peer cuts what it sends too, and the relay puts it together.
    let update = writer.doc.export_updates(&writer.sent).unwrap();
    assert!(update.len() > 2 << 20);
    for part in SyncMessage::parts(&SyncMessage::Update(update).encode(), 1 << 20) {
        writer
            .socket
            .send(Message::Binary(part.into()))
            .await
            .unwrap();
    }
    writer.sent = writer.doc.version();
    writer.settle().await;

    let mut reader = Peer::connect(address, "reader", empty()).await;
    let version = writer.doc.version();
    reader.until(|reader| reader.doc.version() == version).await;
    assert_eq!(reader.text(), writer.text());
    assert!(reader.longest <= 1 << 20, "{} bytes in one", reader.longest);
    assert_eq!(stored(&store).await, writer.text());
}

#[tokio::test]
async fn legacy_client_never_receives_manifest_frames_and_rejects_unnegotiated_tag_4() {
    use lotype_core::{
        MarkSpec, SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION, Schema, SchemaManifest,
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let address = relay(store()).await;
    // Legacy client: sends neither protocol nor capability headers.
    let mut legacy = Peer::connect(address, "reader", empty()).await;

    // Negotiated client connects and sends a manifest with a custom mark.
    let mut req = format!("ws://{address}/docs/notes")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Authorization", "Bearer writer".parse().unwrap());
    req.headers_mut().insert(
        SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION.to_string().parse().unwrap(),
    );
    req.headers_mut().insert(
        SYNC_CAPABILITIES_HEADER,
        SYNC_CAP_SCHEMA_MANIFEST.parse().unwrap(),
    );
    let (mut modern, resp) = connect_async(req).await.unwrap();
    assert_eq!(
        resp.headers()
            .get(SYNC_CAPABILITIES_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some(SYNC_CAP_SCHEMA_MANIFEST)
    );
    let schema = Schema::builtin().mark(lotype_core::MarkSpec::new(
        "highlight",
        lotype_core::Expand::After,
    ));
    let frame = SchemaManifest::from_schema(&schema).encode_frame().unwrap();
    modern.send(Message::Binary(frame.into())).await.unwrap();

    // Legacy client should continue syncing normally without seeing tag 4.
    let (doc, _) = build(blocks![p!["still works"]]);
    let mut writer = Peer::connect(address, "writer", doc).await;
    let text = writer.text();
    legacy.until(|p| p.text() == text).await;

    // Legacy client sending tag 4 without negotiating capability gets closed with POLICY (1008).
    let manifest_bytes = SchemaManifest::from_schema(
        &Schema::builtin().mark(MarkSpec::new("x", lotype_core::Expand::None)),
    )
    .encode_frame()
    .unwrap();
    legacy
        .socket
        .send(Message::Binary(manifest_bytes.into()))
        .await
        .unwrap();
    assert_eq!(legacy.closed().await, Some(POLICY));
    writer.settle().await;
}

#[tokio::test]
async fn unsupported_protocol_header_is_rejected_with_426() {
    use lotype_core::SYNC_PROTOCOL_HEADER;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let address = relay(store()).await;
    let mut req = format!("ws://{address}/docs/notes")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Authorization", "Bearer writer".parse().unwrap());
    req.headers_mut()
        .insert(SYNC_PROTOCOL_HEADER, "99".parse().unwrap());
    match connect_async(req).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 426),
        other => panic!("expected 426 Upgrade Required, got: {other:?}"),
    }
}

#[tokio::test]
async fn handshake_handles_case_insensitive_bearer_and_multi_value_headers() {
    use lotype_core::{
        SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION,
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let address = relay(store()).await;
    let base_req = || {
        format!("ws://{address}/docs/notes")
            .into_client_request()
            .unwrap()
    };

    // Lowercase Bearer scheme and split capability headers succeed.
    let mut req = base_req();
    req.headers_mut()
        .insert("Authorization", "bearer writer".parse().unwrap());
    req.headers_mut()
        .append(SYNC_CAPABILITIES_HEADER, "other-cap".parse().unwrap());
    req.headers_mut().append(
        SYNC_CAPABILITIES_HEADER,
        SYNC_CAP_SCHEMA_MANIFEST.parse().unwrap(),
    );
    let (_socket, resp) = connect_async(req).await.unwrap();
    assert_eq!(
        resp.headers()
            .get(SYNC_CAPABILITIES_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some(SYNC_CAP_SCHEMA_MANIFEST)
    );

    // Duplicate Authorization headers are rejected with 401.
    let mut dup_auth = base_req();
    dup_auth
        .headers_mut()
        .append("Authorization", "Bearer writer".parse().unwrap());
    dup_auth
        .headers_mut()
        .append("Authorization", "Bearer reader".parse().unwrap());
    match connect_async(dup_auth).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 401),
        other => panic!("expected 401 Unauthorized, got: {other:?}"),
    }

    // Empty Bearer token is rejected with 401.
    let mut empty_bearer = base_req();
    empty_bearer
        .headers_mut()
        .insert("Authorization", "Bearer ".parse().unwrap());
    match connect_async(empty_bearer).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 401),
        other => panic!("expected 401 Unauthorized, got: {other:?}"),
    }

    // Conflicting duplicate protocol headers are rejected with 426.
    let mut dup_proto = base_req();
    dup_proto
        .headers_mut()
        .insert("Authorization", "Bearer writer".parse().unwrap());
    dup_proto.headers_mut().append(
        SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION.to_string().parse().unwrap(),
    );
    dup_proto
        .headers_mut()
        .append(SYNC_PROTOCOL_HEADER, "99".parse().unwrap());
    match connect_async(dup_proto).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 426),
        other => panic!("expected 426 Upgrade Required, got: {other:?}"),
    }
}

async fn connect_manifest_peer(
    address: std::net::SocketAddr,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    use lotype_core::{
        SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION,
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let mut req = format!("ws://{address}/docs/notes")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    req.headers_mut().insert(
        SYNC_PROTOCOL_HEADER,
        SYNC_PROTOCOL_VERSION.to_string().parse().unwrap(),
    );
    req.headers_mut().insert(
        SYNC_CAPABILITIES_HEADER,
        SYNC_CAP_SCHEMA_MANIFEST.parse().unwrap(),
    );
    connect_async(req).await.unwrap().0
}

async fn next_close_code(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Option<u16> {
    use futures_util::StreamExt;
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(5));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => panic!("timed out waiting for close frame"),
            msg = socket.next() => match msg {
                Some(Ok(Message::Close(frame))) => return frame.map(|f| u16::from(f.code)),
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => return None,
            }
        }
    }
}

#[tokio::test]
async fn reader_and_wrong_version_manifest_frames_close_with_policy() {
    use lotype_core::{Expand, MarkSpec, Schema, SchemaManifest};

    let address = relay(store()).await;
    let valid_frame = SchemaManifest::from_schema(
        &Schema::builtin().mark(MarkSpec::new("highlight", Expand::After)),
    )
    .encode_frame()
    .unwrap();

    // Negotiated reader cannot publish manifests.
    let mut reader = connect_manifest_peer(address, "reader").await;
    reader
        .send(Message::Binary(valid_frame.into()))
        .await
        .unwrap();
    assert_eq!(next_close_code(&mut reader).await, Some(POLICY));

    // Writer sending a manifest with a mismatched protocol_version is closed.
    let mut bad_manifest = SchemaManifest::from_schema(&Schema::builtin());
    bad_manifest.protocol_version = 99;
    let bad_frame = bad_manifest.encode_frame().unwrap();
    let mut writer = connect_manifest_peer(address, "writer").await;
    writer
        .send(Message::Binary(bad_frame.into()))
        .await
        .unwrap();
    assert_eq!(next_close_code(&mut writer).await, Some(POLICY));
}

#[tokio::test]
async fn repeated_large_manifests_keep_room_functional() {
    use futures_util::StreamExt;
    use lotype_core::{
        Expand, MAX_MANIFEST_BYTES, MarkManifest, SYNC_MANIFEST_TAG, SYNC_PROTOCOL_VERSION,
        SchemaManifest,
    };

    let address = relay(store()).await;
    let mut writer = connect_manifest_peer(address, "writer").await;

    // Publish several batches of long mark names that together exceed MAX_MANIFEST_BYTES.
    for batch in 0..4 {
        let manifest = SchemaManifest {
            protocol_version: SYNC_PROTOCOL_VERSION,
            marks: (0..60)
                .map(|i| MarkManifest {
                    name: format!("b{batch}_m{i:03}_{}", "x".repeat(100)),
                    expand: Expand::After,
                })
                .collect(),
            blocks: Vec::new(),
            inlines: Vec::new(),
        };
        let frame = manifest.encode_frame().unwrap();
        assert!(frame.len() <= MAX_MANIFEST_BYTES + 1);
        writer.send(Message::Binary(frame.into())).await.unwrap();
    }

    // A late-joining manifest-capable peer still receives a valid, decodable manifest greeting.
    let mut late = connect_manifest_peer(address, "reader").await;
    let greeting = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(Ok(Message::Binary(bytes))) = late.next().await {
            if bytes.first() == Some(&SYNC_MANIFEST_TAG) {
                return SchemaManifest::decode_frame(&bytes)
                    .expect("room manifest greeting must stay decodable")
                    .expect("tag 4 must decode as manifest");
            }
        }
        panic!("did not receive manifest greeting");
    })
    .await
    .expect("timed out waiting for manifest greeting");
    assert!(greeting.encode().unwrap().len() <= MAX_MANIFEST_BYTES);
    assert!(!greeting.marks.is_empty());

    // Normal document sync continues to work in the same room.
    let (doc, _) = build(blocks![p!["still syncing"]]);
    let editor = Peer::connect(address, "writer", doc).await;
    let mut viewer = Peer::connect(address, "reader", empty()).await;
    let text = editor.text();
    viewer.until(|p| p.text() == text).await;
}
