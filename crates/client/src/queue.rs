//! Bounded outbound command queue used while offline or reconnecting.

use std::collections::VecDeque;

use lotype_core::Version;

use crate::ClientCommand;

/// Maximum number of queued document updates retained during reconnect backoff.
pub(crate) const MAX_PENDING_UPDATES: usize = 256;

/// Queues commands awaiting delivery on the next active socket.
///
/// `Version` and `Presence` commands coalesce to the latest value so reconnects
/// never burst stale heartbeats, while `Update` deltas stay FIFO and bounded.
#[derive(Default)]
pub(crate) struct PendingQueue {
    latest_version: Option<Version>,
    updates: VecDeque<Vec<u8>>,
    latest_presence: Option<Vec<u8>>,
}

impl PendingQueue {
    /// Queues a command received while disconnected. Returns `true` if an older
    /// update was dropped to stay within [`MAX_PENDING_UPDATES`].
    pub(crate) fn push_back(&mut self, cmd: ClientCommand) -> bool {
        match cmd {
            ClientCommand::Version(version) => {
                self.latest_version = Some(version);
                false
            }
            ClientCommand::Presence(presence) => {
                self.latest_presence = Some(presence);
                false
            }
            ClientCommand::Update(update) => {
                let evicted = if self.updates.len() >= MAX_PENDING_UPDATES {
                    self.updates.pop_front();
                    true
                } else {
                    false
                };
                self.updates.push_back(update);
                evicted
            }
            ClientCommand::Disconnect => false,
        }
    }

    /// Re-queues a command that failed to send on a live socket without
    /// overwriting newer coalesced `Version` or `Presence` values.
    pub(crate) fn push_front(&mut self, cmd: ClientCommand) {
        match cmd {
            ClientCommand::Version(version) => {
                self.latest_version.get_or_insert(version);
            }
            ClientCommand::Presence(presence) => {
                self.latest_presence.get_or_insert(presence);
            }
            ClientCommand::Update(update) => {
                if self.updates.len() < MAX_PENDING_UPDATES {
                    self.updates.push_front(update);
                }
            }
            ClientCommand::Disconnect => {}
        }
    }

    /// Pops the next command to flush: latest `Version`, FIFO `Update`s, then
    /// latest `Presence`.
    pub(crate) fn pop_front(&mut self) -> Option<ClientCommand> {
        if let Some(version) = self.latest_version.take() {
            return Some(ClientCommand::Version(version));
        }
        if let Some(update) = self.updates.pop_front() {
            return Some(ClientCommand::Update(update));
        }
        self.latest_presence.take().map(ClientCommand::Presence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_presence_and_version_and_bounds_updates() {
        let mut queue = PendingQueue::default();

        queue.push_back(ClientCommand::Presence(vec![1]));
        queue.push_back(ClientCommand::Presence(vec![2]));
        queue.push_back(ClientCommand::Version(Version::default()));

        let mut evicted = 0;
        for i in 0..(MAX_PENDING_UPDATES + 5) {
            if queue.push_back(ClientCommand::Update(vec![i as u8])) {
                evicted += 1;
            }
        }
        assert_eq!(evicted, 5);

        // First command flushed is the coalesced Version.
        assert!(matches!(queue.pop_front(), Some(ClientCommand::Version(_))));

        // Then the newest MAX_PENDING_UPDATES updates in FIFO order.
        let mut updates = Vec::new();
        for _ in 0..MAX_PENDING_UPDATES {
            match queue.pop_front() {
                Some(ClientCommand::Update(bytes)) => updates.push(bytes[0]),
                other => panic!("expected queued update, got {other:?}"),
            }
        }
        assert_eq!(updates.len(), MAX_PENDING_UPDATES);
        assert_eq!(updates[0], 5);
        assert_eq!(*updates.last().unwrap(), (MAX_PENDING_UPDATES + 4) as u8);

        // After Version and Updates, only the latest coalesced Presence remains.
        assert_eq!(queue.pop_front(), Some(ClientCommand::Presence(vec![2])));
        assert!(queue.pop_front().is_none());

        // push_front does not overwrite a newer coalesced presence.
        queue.push_back(ClientCommand::Presence(vec![9]));
        queue.push_front(ClientCommand::Presence(vec![1]));
        assert_eq!(queue.pop_front(), Some(ClientCommand::Presence(vec![9])));
        assert!(queue.pop_front().is_none());
    }
}
