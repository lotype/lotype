//! Realtime WebSocket sync client connecting `lotype-core` documents to
//! `lotype-server`, with backward-compatible HTTP upgrade negotiation for
//! [`SchemaManifest`] exchange.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod queue;
mod session;

use std::fmt;
use std::time::Duration;

use lotype_core::{SchemaManifest, Version};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// Default maximum chunk size for outbound `SyncMessage::Part` frames (1 MiB).
pub const DEFAULT_PART_SIZE: usize = 1 << 20;

/// Default maximum reassembled inbound update size (64 MiB).
pub const DEFAULT_MAX_UPDATE_BYTES: usize = 64 << 20;

/// Default timeout for establishing a WebSocket connection.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default timeout for sending a WebSocket frame.
pub const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// Configuration for a [`connect`] sync session.
#[derive(Clone)]
#[non_exhaustive]
pub struct ClientConfig {
    /// Full WebSocket endpoint URL for the target document (for example, `ws://127.0.0.1:8080/docs/my-page`).
    pub url: String,
    /// Bearer token sent in `Authorization: Bearer <token>`.
    pub token: String,
    /// Optional local schema manifest to advertise via `x-lotype-capabilities: schema-manifest`.
    pub manifest: Option<SchemaManifest>,
    /// Sync protocol version sent in `x-lotype-protocol`. Defaults to [`lotype_core::SYNC_PROTOCOL_VERSION`].
    pub protocol_version: u16,
    /// Maximum encoded frame size for outbound updates before splitting into `Part` frames.
    pub part_size_bytes: usize,
    /// Maximum payload size accepted when reassembling inbound `Part` + `Update` frames.
    pub max_update_bytes: usize,
    /// Initial reconnect backoff after a transient disconnect.
    pub initial_backoff: Duration,
    /// Upper bound for exponential reconnect backoff.
    pub max_backoff: Duration,
    /// Timeout for establishing a WebSocket connection.
    pub connect_timeout: Duration,
    /// Timeout for sending a WebSocket frame.
    pub send_timeout: Duration,
}

impl ClientConfig {
    /// Builds a configuration targeting `url` with bearer `token` and default limits.
    pub fn new(url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            token: token.into(),
            manifest: None,
            protocol_version: lotype_core::SYNC_PROTOCOL_VERSION,
            part_size_bytes: DEFAULT_PART_SIZE,
            max_update_bytes: DEFAULT_MAX_UPDATE_BYTES,
            initial_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(15),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            send_timeout: DEFAULT_SEND_TIMEOUT,
        }
    }

    /// Advertises `manifest` when the server negotiates the `schema-manifest` capability.
    pub fn with_manifest(mut self, manifest: SchemaManifest) -> Self {
        self.manifest = Some(manifest);
        self
    }

    /// Overrides the advertised `x-lotype-protocol` version (useful for testing version rejection).
    pub fn with_protocol_version(mut self, version: u16) -> Self {
        self.protocol_version = version;
        self
    }

    /// Overrides reconnect backoff bounds.
    pub fn with_backoff(mut self, initial: Duration, max: Duration) -> Self {
        self.initial_backoff = initial;
        self.max_backoff = max.max(initial);
        self
    }

    /// Overrides connection and frame send timeouts.
    pub fn with_timeouts(mut self, connect: Duration, send: Duration) -> Self {
        self.connect_timeout = connect;
        self.send_timeout = send;
        self
    }

    /// Overrides the maximum outbound encoded frame size before splitting into `Part` frames.
    ///
    /// Values below `2` are clamped to `2` because `SyncMessage::parts` requires a header byte
    /// plus at least one payload byte per frame.
    pub fn with_part_size(mut self, bytes: usize) -> Self {
        self.part_size_bytes = bytes.max(2);
        self
    }

    /// Overrides the maximum reassembled inbound update payload size in bytes.
    pub fn with_max_update_bytes(mut self, bytes: usize) -> Self {
        self.max_update_bytes = bytes;
        self
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token = if self.token.is_empty() {
            ""
        } else {
            "[REDACTED]"
        };
        f.debug_struct("ClientConfig")
            .field("url", &self.url)
            .field("token", &token)
            .field("manifest", &self.manifest)
            .field("protocol_version", &self.protocol_version)
            .field("part_size_bytes", &self.part_size_bytes)
            .field("max_update_bytes", &self.max_update_bytes)
            .field("initial_backoff", &self.initial_backoff)
            .field("max_backoff", &self.max_backoff)
            .field("connect_timeout", &self.connect_timeout)
            .field("send_timeout", &self.send_timeout)
            .finish()
    }
}

/// High-level lifecycle state of a sync connection.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyncStatus {
    /// Opening a WebSocket connection.
    Connecting,
    /// Connected and exchanging sync frames.
    Connected,
    /// Waiting to reconnect after a transient error or close code (`1011`/`1013`).
    Reconnecting {
        /// One-based reconnect attempt count.
        attempt: u32,
        /// Delay before the next dial attempt.
        delay: Duration,
    },
    /// Rejected with HTTP `401 Unauthorized`; client stops retrying.
    Unauthorized,
    /// Rejected with HTTP `426 Upgrade Required`; client stops retrying.
    UpgradeRequired,
    /// Closed by the relay with WebSocket code `1008` (policy); client stops retrying.
    PolicyClosed,
    /// Closed cleanly after [`ClientCommand::Disconnect`].
    Disconnected,
}

/// Events emitted by the background sync task to the owning document/UI thread.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClientEvent {
    /// Connection status transitioned.
    Status(SyncStatus),
    /// WebSocket upgrade completed with the negotiated protocol and capability flags.
    ///
    /// Callers should resend [`ClientCommand::Version`] after every `Connected` event
    /// so any server updates missed while disconnected are pulled immediately.
    Connected {
        /// Protocol version echoed by the server in `x-lotype-protocol`, if any.
        negotiated_protocol: Option<u16>,
        /// Whether the server opted into `schema-manifest` frames (tag `4`).
        schema_manifest: bool,
    },
    /// The server asked for updates missing since `Version` (writers only).
    ServerVersion(Version),
    /// Reassembled document update bytes ready for `Editor::import` / `Document::import`.
    RemoteUpdate(Vec<u8>),
    /// Presence payload ready for `Presence::apply`.
    RemotePresence(Vec<u8>),
    /// Merged or peer schema manifest received on a manifest-negotiated connection.
    RemoteManifest(SchemaManifest),
    /// The sync task could not decode a frame or hit an unexpected transport error.
    Error(String),
}

/// Commands sent from the owning document/UI thread to the background sync task.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClientCommand {
    /// Requests updates the client lacks since the given [`Version`].
    Version(Version),
    /// Sends a local document update delta (split automatically into `Part` frames if large).
    Update(Vec<u8>),
    /// Sends an encoded presence packet.
    Presence(Vec<u8>),
    /// Gracefully closes the connection and stops reconnecting.
    Disconnect,
}

/// Cloneable command sender for a running [`SyncHandle`].
#[derive(Clone)]
pub struct ClientSender {
    commands: mpsc::UnboundedSender<ClientCommand>,
    disconnect: watch::Sender<bool>,
}

impl fmt::Debug for ClientSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientSender")
            .field("closed", &self.commands.is_closed())
            .finish()
    }
}

impl ClientSender {
    /// Queues a command to send on the active WebSocket connection.
    ///
    /// Non-disconnect commands queued during reconnect backoff are buffered in FIFO
    /// order and flushed after the next connection succeeds.
    pub fn send(&self, cmd: ClientCommand) -> bool {
        if matches!(cmd, ClientCommand::Disconnect) {
            let _ = self.disconnect.send(true);
        }
        self.commands.send(cmd).is_ok()
    }
}

/// Handle to a running background sync session.
pub struct SyncHandle {
    /// Inbound event stream for the owning thread.
    pub events: mpsc::UnboundedReceiver<ClientEvent>,
    commands: mpsc::UnboundedSender<ClientCommand>,
    disconnect: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl fmt::Debug for SyncHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncHandle")
            .field("closed", &self.commands.is_closed())
            .field("finished", &self.task.is_finished())
            .finish()
    }
}

impl SyncHandle {
    /// Returns a cloneable sender for forwarding updates or presence from UI callbacks.
    pub fn sender(&self) -> ClientSender {
        ClientSender {
            commands: self.commands.clone(),
            disconnect: self.disconnect.clone(),
        }
    }

    /// Queues a command to send on the active WebSocket connection.
    ///
    /// Non-disconnect commands queued during reconnect backoff are buffered in FIFO
    /// order and flushed after the next connection succeeds. Callers should still
    /// resend [`ClientCommand::Version`] on each [`ClientEvent::Connected`].
    ///
    /// Returns `false` if the background task has already stopped.
    pub fn send(&self, cmd: ClientCommand) -> bool {
        if matches!(cmd, ClientCommand::Disconnect) {
            let _ = self.disconnect.send(true);
        }
        self.commands.send(cmd).is_ok()
    }

    /// Requests a graceful disconnect without waiting for the task to finish.
    pub fn disconnect(&self) {
        let _ = self.disconnect.send(true);
        let _ = self.commands.send(ClientCommand::Disconnect);
    }

    /// Waits for the background sync task to exit.
    pub async fn join(self) {
        let _ = self.task.await;
    }

    /// Aborts the background sync task immediately.
    pub fn abort(&self) {
        self.task.abort();
    }
}

/// Spawns a background WebSocket sync task on the current Tokio runtime.
pub fn connect(config: ClientConfig) -> SyncHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (disconnect_tx, disconnect_rx) = watch::channel(false);
    let (evt_tx, evt_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(session::run(config, cmd_rx, disconnect_rx, evt_tx));
    SyncHandle {
        events: evt_rx,
        commands: cmd_tx,
        disconnect: disconnect_tx,
        task,
    }
}

#[cfg(test)]
mod tests {
    use super::ClientConfig;

    #[test]
    fn client_config_debug_redacts_token() {
        let cfg = ClientConfig::new("ws://localhost/doc", "super-secret-token");
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("super-secret-token"));
        assert!(rendered.contains("[REDACTED]"));

        let empty = ClientConfig::new("ws://localhost/doc", "");
        let rendered_empty = format!("{empty:?}");
        assert!(!rendered_empty.contains("[REDACTED]"));
    }

    #[test]
    fn config_size_builders_clamp_part_size() {
        let cfg = ClientConfig::new("ws://localhost/doc", "tok")
            .with_part_size(0)
            .with_max_update_bytes(1024);
        assert_eq!(cfg.part_size_bytes, 2);
        assert_eq!(cfg.max_update_bytes, 1024);
    }
}
