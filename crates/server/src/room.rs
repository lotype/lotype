use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::ws::close_code;
use lotype_core::{
    Document, Error, PRESENCE_TIMEOUT, SYNC_PROTOCOL_VERSION, SchemaManifest, SyncMessage, Version,
};
use lotype_storage::{DocId, DocStore, StoreError, restore};
use tokio::sync::broadcast;

/// How many messages a client can be behind the others before it is
/// closed, to connect again and get what it lacks at once.
const BACKLOG: usize = 1024;

/// In place of a client's number, where a message is for all of them.
pub(crate) const EVERYONE: u64 = u64::MAX;

/// What an update brought a room, and the client not to send it to.
pub(crate) type Brought = (u64, Vec<u8>);

/// An update, presence, or schema manifest on the relay, with the connection to skip.
pub(crate) type Relayed = (u64, Bytes);

/// A document with clients connected, kept in memory while any is.
pub(crate) struct Room {
    /// `None` once Loro panicked in it.
    doc: Mutex<Option<Document>>,
    /// What each client last said of itself, as the message the others
    /// got, and when.
    present: Mutex<HashMap<u64, (Bytes, Instant)>>,
    /// Merged schema manifest announced by manifest-capable clients in this room.
    manifest: Mutex<Option<SchemaManifest>>,
    /// Held from importing an update until it is stored, and to say what
    /// the room has: so nothing leaves the room that the store has not,
    /// and no update is on its way to the store when the room is given up.
    pub(crate) stored: tokio::sync::Mutex<()>,
    /// Messages for the clients, each with the number of the one not to
    /// send it to: the client it came of.
    pub(crate) relay: broadcast::Sender<Relayed>,
    /// The room has what the store has not, or no document. See [`Room::fail`].
    failed: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Room {
    fn new(stored: Vec<Vec<u8>>) -> Result<Self, StoreError> {
        let doc = restore(stored)?;
        // The room sends updates, which are of no use without the history.
        if doc.is_shallow() {
            return Err("the stored document has no history".into());
        }
        Ok(Self {
            doc: Mutex::new(Some(doc)),
            present: Mutex::default(),
            manifest: Mutex::new(None),
            stored: tokio::sync::Mutex::default(),
            relay: broadcast::channel(BACKLOG).0,
            failed: AtomicBool::new(false),
        })
    }

    /// Reads or changes the document, or gives the code to close the client
    /// with. Loro checks what it imports, but bytes can be made that it
    /// panics on, and it panics again when a document it panicked in is
    /// used or dropped. Such a document is left where it is, never dropped,
    /// and the room given up.
    fn with_doc<T>(
        &self,
        work: impl FnOnce(&mut Document) -> lotype_core::Result<T>,
    ) -> Result<T, u16> {
        let mut slot = lock(&self.doc);
        let doc = slot.as_mut().filter(|_| !self.failed());
        let doc = doc.ok_or(close_code::ERROR)?;
        match catch_unwind(AssertUnwindSafe(|| work(doc))) {
            Ok(done) => done.map_err(|_| close_code::POLICY),
            Err(_) => {
                std::mem::forget(slot.take());
                self.fail();
                Err(close_code::ERROR)
            }
        }
    }

    pub(crate) fn version(&self) -> Result<Version, u16> {
        self.with_doc(|doc| Ok(doc.version()))
    }

    pub(crate) fn updates_since(&self, version: &Version) -> Result<Vec<u8>, u16> {
        self.with_doc(|doc| doc.export_updates(version))
    }

    /// Merges an update. Gives what it brought the room, as an update of
    /// the room's own to store and pass on, with the number of the client
    /// that has it all already, and whether the update was all good.
    ///
    /// What the room made holds everything that came into the document
    /// with the update, and nothing a client made up. That can be changes
    /// of others that came before and waited for these: then no client has
    /// it all, the one that sent the update either.
    pub(crate) fn import(&self, update: &[u8], from: u64) -> Result<(Option<Brought>, bool), u16> {
        self.with_doc(|doc| {
            let before = doc.version();
            // Loro can fail to say what waits; then something does.
            let has = match doc.export_waiting() {
                Ok(None) => from,
                _ => EVERYONE,
            };
            let valid = doc.import(update).is_ok();
            // A snapshot without its history leaves a document whose
            // updates are of no use to anyone. And what the room has and
            // cannot say is nothing to keep it for.
            let brought = match doc.version() == before {
                true => Ok(None),
                false if doc.is_shallow() => Err(Error::InvalidUpdate("no history".into())),
                false => doc
                    .export_updates(&before)
                    .map(|update| Some((has, update))),
            };
            brought
                .inspect_err(|_| self.fail())
                .map(|brought| (brought, valid))
        })
    }

    /// Keeps what a client says of itself for those who come later, and
    /// passes it on. A presence of only the client's number is its leaving.
    pub(crate) fn publish(&self, client: u64, presence: Vec<u8>) {
        if self.failed() {
            return;
        }
        let left = presence.len() == size_of::<u64>();
        let message = Bytes::from(SyncMessage::Presence(presence).encode());
        let mut present = lock(&self.present);
        let should_send = match left {
            true => present.remove(&client).is_some(),
            false => {
                present.insert(client, (message.clone(), Instant::now()));
                true
            }
        };
        if should_send && !self.failed() {
            // Under the lock, so that the clients hear it in the order kept.
            let _ = self.relay.send((client, message));
        }
    }

    /// Merges a peer's schema manifest into the room and relays any new entries
    /// to manifest-capable clients.
    pub(crate) fn publish_manifest(&self, client: u64, incoming: SchemaManifest) {
        let mut slot = lock(&self.manifest);
        let mut candidate = slot.clone().unwrap_or_else(|| SchemaManifest {
            protocol_version: SYNC_PROTOCOL_VERSION,
            marks: Vec::new(),
            blocks: Vec::new(),
            inlines: Vec::new(),
        });
        // Commit only after encoding succeeds so the room manifest never gets stuck oversized.
        if candidate.merge(&incoming)
            && let Ok(frame) = candidate.encode_frame()
        {
            *slot = Some(candidate);
            let _ = self.relay.send((client, Bytes::from(frame)));
        }
    }

    /// Subscribes from the point at which the initial presence (and optional
    /// schema manifest) was read.
    pub(crate) fn subscribe(
        &self,
        include_manifest: bool,
    ) -> (broadcast::Receiver<Relayed>, Vec<Bytes>) {
        self.subscribe_with(include_manifest, || {})
    }

    fn subscribe_with(
        &self,
        include_manifest: bool,
        after_subscribe: impl FnOnce(),
    ) -> (broadcast::Receiver<Relayed>, Vec<Bytes>) {
        let present = lock(&self.present);
        let manifest = lock(&self.manifest);
        // publish and publish_manifest hold their locks through the send, so
        // an older event cannot overtake a newer snapshot.
        let receiver = self.relay.subscribe();
        after_subscribe();
        let fresh = present
            .values()
            .filter(|(_, said)| said.elapsed() < PRESENCE_TIMEOUT);
        let mut snapshot: Vec<Bytes> = fresh.map(|(message, _)| message.clone()).collect();
        if include_manifest
            && let Some(merged) = manifest.as_ref()
            && let Ok(frame) = merged.encode_frame()
        {
            snapshot.push(Bytes::from(frame));
        }
        (receiver, snapshot)
    }

    /// Gives the room up, as it has what the store does not. Its clients
    /// are closed, and connecting again they find a room made of what is
    /// stored, which asks them for the rest.
    pub(crate) fn fail(&self) {
        self.failed.store(true, Ordering::Relaxed);
        // Wakes the clients.
        let _ = self.relay.send((EVERYONE, Bytes::new()));
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

type Slot = Arc<tokio::sync::Mutex<Weak<Room>>>;

/// The rooms with clients in them.
#[derive(Default)]
pub(crate) struct Rooms(Mutex<HashMap<DocId, Slot>>);

impl Rooms {
    /// The document's room, loaded from the store when no client has it
    /// open. Clients of one document wait for its load, and no others.
    pub(crate) async fn join(
        &self,
        store: &impl DocStore,
        doc: &DocId,
    ) -> Result<Arc<Room>, StoreError> {
        let slot = {
            let mut rooms = lock(&self.0);
            // A slot goes when no client is in its room or on the way there.
            rooms.retain(|_, slot| {
                let open = |slot: &Slot| slot.try_lock().is_ok_and(|room| room.strong_count() > 0);
                Arc::strong_count(slot) > 1 || open(slot)
            });
            Arc::clone(rooms.entry(doc.clone()).or_default())
        };
        let mut slot = slot.lock().await;
        if let Some(room) = slot.upgrade().filter(|room| !room.failed()) {
            return Ok(room);
        }
        // Apart from the other tasks: a large document takes a while.
        let stored = store.load(doc).await?;
        let room = tokio::task::spawn_blocking(|| Room::new(stored)).await??;
        let room = Arc::new(room);
        *slot = Arc::downgrade(&room);
        Ok(room)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{TryLockError, mpsc};
    use std::time::Duration;

    use lotype_core::{Document, Presence, Schema, SyncMessage};
    use tokio::sync::broadcast::error::TryRecvError;

    use super::Room;

    #[test]
    fn a_publish_after_subscription_waits_for_the_presence_snapshot() {
        let deadline = Duration::from_secs(2);
        let room = Room::new(Vec::new()).unwrap();
        let doc = Document::new(Schema::new());
        let presence = |name| {
            let mut bytes = Presence::publish(&doc, name, 0, None);
            Presence::readdress(&mut bytes, 1).unwrap();
            bytes
        };
        let original = presence("original");
        room.publish(1, original.clone());
        let latest = presence("latest");
        let (subscribed, begin_publish) = mpsc::channel();
        let (checked, publisher_waits) = mpsc::channel();
        let (mut updates, snapshot) = std::thread::scope(|threads| {
            let room = &room;
            let update = latest.clone();
            threads.spawn(move || {
                begin_publish
                    .recv_timeout(deadline)
                    .expect("receiver was not created");
                let blocked = matches!(room.present.try_lock(), Err(TryLockError::WouldBlock));
                checked.send(blocked).unwrap();
                room.publish(1, update);
            });
            room.subscribe_with(false, || {
                subscribed.send(()).unwrap();
                assert!(
                    publisher_waits
                        .recv_timeout(deadline)
                        .expect("publisher did not check the lock"),
                    "presence changed between subscription and snapshot"
                );
            })
        });

        assert_eq!(snapshot.len(), 1);
        assert_eq!(
            SyncMessage::decode(&snapshot[0]).unwrap(),
            SyncMessage::Presence(original)
        );
        let (peer, bytes) = updates.try_recv().unwrap();
        assert_eq!(peer, 1);
        assert_eq!(
            SyncMessage::decode(&bytes).unwrap(),
            SyncMessage::Presence(latest)
        );
        assert!(matches!(updates.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn redundant_leaves_and_failed_room_publishes_are_dropped() {
        let room = Room::new(Vec::new()).unwrap();
        let (mut updates, _) = room.subscribe(false);
        let doc = Document::new(Schema::new());
        let mut join = Presence::publish(&doc, "Ann", 0, None);
        Presence::readdress(&mut join, 7).unwrap();
        let leave = 7_u64.to_le_bytes().to_vec();

        // Leave without prior presence does not broadcast.
        room.publish(7, leave.clone());
        assert!(matches!(updates.try_recv(), Err(TryRecvError::Empty)));

        // Join followed by leave broadcasts each once; second leave is ignored.
        room.publish(7, join.clone());
        room.publish(7, leave.clone());
        room.publish(7, leave.clone());
        assert_eq!(updates.try_recv().unwrap().0, 7);
        assert_eq!(updates.try_recv().unwrap().0, 7);
        assert!(matches!(updates.try_recv(), Err(TryRecvError::Empty)));

        // Failed rooms suppress further presence publishes.
        room.fail();
        let _ = updates.try_recv().unwrap(); // wake-up marker from fail()
        room.publish(7, join);
        room.publish(7, leave);
        assert!(matches!(updates.try_recv(), Err(TryRecvError::Empty)));
    }
}
