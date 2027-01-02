use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use lotype_core::{
    Presence, SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_MANIFEST_TAG,
    SYNC_PROTOCOL_HEADER, SYNC_PROTOCOL_VERSION, SchemaManifest, SyncMessage, SyncParts,
    header_has_capability,
};

use crate::room::{Room, Rooms};
use crate::{Access, Authorizer, DocId, DocStore};

/// A client that takes no message for this long is gone, whatever its
/// connection says.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// An update goes in messages of no more than this, as [`SyncMessage::parts`]
/// cuts it: a client's WebSocket takes only so much in one.
const PART: usize = 1 << 20;

/// And one that comes in parts is no longer than this together, the most
/// one message can be.
const MAX_UPDATE: usize = 64 << 20;

struct Relay<A, S> {
    authorizer: A,
    store: S,
    rooms: Rooms,
    clients: AtomicU64,
}

/// The relay, to nest in the application's router: `/{document id}` is the
/// WebSocket of that document.
pub fn router<A: Authorizer, S: DocStore>(authorizer: A, store: S) -> Router {
    let relay = Relay {
        authorizer,
        store,
        rooms: Rooms::default(),
        clients: AtomicU64::new(0),
    };
    Router::new()
        .route("/{doc}", any(connect::<A, S>))
        .with_state(Arc::new(relay))
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let raw = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = raw.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("Bearer")
        .then_some(token)
        .filter(|token| !token.is_empty())
}

fn negotiate_protocol(headers: &HeaderMap) -> Result<bool, StatusCode> {
    let mut seen = false;
    for raw in headers.get_all(SYNC_PROTOCOL_HEADER) {
        seen = true;
        let parsed = raw.to_str().ok().and_then(|v| v.trim().parse::<u16>().ok());
        if parsed != Some(SYNC_PROTOCOL_VERSION) {
            return Err(StatusCode::UPGRADE_REQUIRED);
        }
    }
    Ok(seen)
}

fn has_capability(headers: &HeaderMap, capability: &str) -> bool {
    headers
        .get_all(SYNC_CAPABILITIES_HEADER)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| header_has_capability(v, capability))
}

async fn connect<A: Authorizer, S: DocStore>(
    State(relay): State<Arc<Relay<A, S>>>,
    Path(doc): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let doc = DocId::new(doc);
    let access = match bearer_token(&headers) {
        Some(token) => relay.authorizer.authorize(token, &doc).await,
        None => Err(crate::AuthError),
    };
    let Ok(access) = access else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let negotiated_protocol = match negotiate_protocol(&headers) {
        Ok(negotiated) => negotiated,
        Err(status) => return status.into_response(),
    };
    let schema_manifest = has_capability(&headers, SYNC_CAP_SCHEMA_MANIFEST);

    let Ok(room) = relay.rooms.join(&relay.store, &doc).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut response = upgrade.on_upgrade(move |socket| async move {
        let client = Client {
            id: relay.clients.fetch_add(1, Ordering::Relaxed),
            access,
            schema_manifest,
            doc,
            room,
        };
        client.serve(socket, &relay.store).await;
        // The others need not wait to stop hearing of it.
        let left = client.id.to_le_bytes().to_vec();
        client.room.publish(client.id, left);
    });
    if negotiated_protocol || schema_manifest {
        let version = SYNC_PROTOCOL_VERSION.to_string();
        if let Ok(value) = HeaderValue::from_str(&version) {
            response.headers_mut().insert(SYNC_PROTOCOL_HEADER, value);
        }
    }
    if schema_manifest {
        response.headers_mut().insert(
            SYNC_CAPABILITIES_HEADER,
            HeaderValue::from_static(SYNC_CAP_SCHEMA_MANIFEST),
        );
    }
    response
}

struct Client {
    id: u64,
    access: Access,
    schema_manifest: bool,
    doc: DocId,
    room: Arc<Room>,
}

async fn send(socket: &mut WebSocket, message: Message) -> bool {
    let sent = tokio::time::timeout(SEND_TIMEOUT, socket.send(message));
    matches!(sent.await, Ok(Ok(())))
}

/// Sends an encoded message, a long update in parts.
async fn send_sync(socket: &mut WebSocket, encoded: &[u8]) -> bool {
    for part in SyncMessage::parts(encoded, PART) {
        if !send(socket, Message::Binary(part.into())).await {
            return false;
        }
    }
    true
}

/// Runs work on a document where it holds up no other task: a large one
/// takes a while to import or to export.
async fn apart<T: Send + 'static>(
    room: &Arc<Room>,
    work: impl FnOnce(&Room) -> Result<T, u16> + Send + 'static,
) -> Result<T, u16> {
    let room = Arc::clone(room);
    let done = tokio::task::spawn_blocking(move || work(&room)).await;
    done.unwrap_or(Err(close_code::ERROR))
}

async fn send_close(socket: &mut WebSocket, code: u16) {
    let close = Message::Close(Some(CloseFrame {
        code,
        reason: "".into(),
    }));
    send(socket, close).await;
}

impl Client {
    /// Talks to the client until it leaves or is closed.
    async fn serve(&self, mut socket: WebSocket, store: &impl DocStore) {
        // Listening before the greeting, so nothing falls between them.
        let (mut relayed, mut greeting) = self.room.subscribe(self.schema_manifest);
        if self.room.failed() {
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
        // The answer to the version is an update, which is not for a reader to send.
        if self.access == Access::Write {
            let _stored = self.room.stored.lock().await;
            match apart(&self.room, Room::version).await {
                Ok(version) => greeting.push(SyncMessage::Version(version).encode().into()),
                Err(code) => {
                    send_close(&mut socket, code).await;
                    return;
                }
            }
        }
        if self.room.failed() {
            send_close(&mut socket, close_code::ERROR).await;
            return;
        }
        for message in greeting {
            if !send_sync(&mut socket, &message).await {
                return;
            }
        }
        let mut parts = SyncParts::default();
        let code = loop {
            if self.room.failed() {
                break close_code::ERROR;
            }
            tokio::select! {
                message = socket.recv() => {
                    let bytes = match message {
                        Some(Ok(Message::Binary(bytes))) => bytes,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(Message::Text(_))) => break close_code::UNSUPPORTED,
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    };
                    match self.receive(&bytes, &mut parts, store).await {
                        Ok(Some(answer)) => {
                            if !send_sync(&mut socket, &answer.encode()).await {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(code) => break code,
                    }
                }
                message = relayed.recv() => match message {
                    Ok((from, bytes)) if from != self.id && !self.room.failed() => {
                        if !self.schema_manifest && bytes.first() == Some(&SYNC_MANIFEST_TAG) {
                            continue;
                        }
                        if !send_sync(&mut socket, &bytes).await {
                            return;
                        }
                    }
                    Ok(_) => {}
                    // Too far behind the others to go on from here.
                    Err(_) => break close_code::AGAIN,
                },
            }
        };
        send_close(&mut socket, code).await;
    }

    /// Does what a message from the client asks. Clients are not trusted:
    /// one that sends what it may not, or what is no message, is closed
    /// with the code here.
    async fn receive(
        &self,
        bytes: &[u8],
        parts: &mut SyncParts,
        store: &impl DocStore,
    ) -> Result<Option<SyncMessage>, u16> {
        let room = &self.room;
        if bytes.first() == Some(&SYNC_MANIFEST_TAG) {
            if !self.schema_manifest || self.access != Access::Write {
                return Err(close_code::POLICY);
            }
            let manifest = SchemaManifest::decode_frame(bytes)
                .map_err(|_| close_code::POLICY)?
                .ok_or(close_code::POLICY)?;
            if manifest.protocol_version != SYNC_PROTOCOL_VERSION {
                return Err(close_code::POLICY);
            }
            room.publish_manifest(self.id, manifest);
            return Ok(None);
        }
        let message = SyncMessage::decode(bytes).map_err(|_| close_code::POLICY)?;
        // Before its parts are kept: a reader's are never an update.
        let update = matches!(message, SyncMessage::Update(_) | SyncMessage::Part(_));
        if update && self.access != Access::Write {
            return Err(close_code::POLICY);
        }
        let message = parts.join(message, MAX_UPDATE);
        let Some(message) = message.map_err(|_| close_code::POLICY)? else {
            return Ok(None);
        };
        match message {
            SyncMessage::Version(version) => {
                let _stored = room.stored.lock().await;
                let updates = apart(room, move |room| room.updates_since(&version)).await?;
                return Ok(Some(SyncMessage::Update(updates)));
            }
            SyncMessage::Update(update) => {
                struct FailOnDrop<'a> {
                    room: &'a Room,
                    armed: bool,
                }

                impl Drop for FailOnDrop<'_> {
                    fn drop(&mut self) {
                        if self.armed {
                            self.room.fail();
                        }
                    }
                }

                let _stored = room.stored.lock().await;
                let id = self.id;
                let mut guard = FailOnDrop { room, armed: true };
                let (brought, valid) = match apart(room, move |room| room.import(&update, id)).await
                {
                    Ok(outcome) => outcome,
                    Err(code) => {
                        guard.armed = false;
                        return Err(code);
                    }
                };
                if let Some((has, brought)) = brought {
                    if store.append_update(&self.doc, &brought).await.is_err() {
                        return Err(close_code::ERROR);
                    }
                    guard.armed = false;
                    let message = SyncMessage::Update(brought).encode();
                    let _ = room.relay.send((has, message.into()));
                } else {
                    guard.armed = false;
                }
                if !valid {
                    return Err(close_code::POLICY);
                }
            }
            // Joined with their end above.
            SyncMessage::Part(_) => {}
            SyncMessage::Presence(mut presence) => {
                // Under the client's number, whoever it says it is.
                let own = Presence::readdress(&mut presence, self.id);
                own.map_err(|_| close_code::POLICY)?;
                room.publish(self.id, presence);
            }
            _ => return Err(close_code::POLICY),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lotype_core::{Document, Schema, SyncMessage, SyncParts};
    use tokio::sync::Notify;

    use super::{Client, Rooms};
    use crate::{Access, DocId, DocStore, StoreError};

    #[derive(Clone, Default)]
    struct BlockingStore {
        started: Arc<Notify>,
    }

    impl DocStore for BlockingStore {
        async fn load(&self, _: &DocId) -> Result<Vec<Vec<u8>>, StoreError> {
            Ok(Vec::new())
        }

        async fn append_update(&self, _: &DocId, _: &[u8]) -> Result<(), StoreError> {
            self.started.notify_one();
            std::future::pending::<()>().await;
            Ok(())
        }
    }

    #[tokio::test]
    async fn cancelling_receive_during_append_fails_the_room() {
        let store = BlockingStore::default();
        let doc_id = DocId::new("notes");
        let room = Rooms::default().join(&store, &doc_id).await.unwrap();
        let client = Client {
            id: 1,
            access: Access::Write,
            schema_manifest: false,
            doc: doc_id,
            room: Arc::clone(&room),
        };
        let mut doc = Document::new(Schema::builtin());
        let block = doc.insert_block(None, 0, "paragraph").unwrap();
        doc.insert_text(block, 0, "unsaved").unwrap();
        let encoded = SyncMessage::Update(doc.export_snapshot().unwrap()).encode();
        let mut parts = SyncParts::default();

        let cancelled = tokio::select! {
            _ = client.receive(&encoded, &mut parts, &store) => false,
            () = store.started.notified() => true,
        };
        assert!(cancelled, "expected cancellation while append was pending");
        assert!(room.failed(), "room must fail when append is cancelled");
    }
}
