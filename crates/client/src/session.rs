//! Background WebSocket session loop with Option C upgrade negotiation,
//! `SyncParts` framing, and exponential backoff reconnects.

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lotype_core::{
    SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_MANIFEST_TAG, SYNC_PROTOCOL_HEADER,
    SchemaManifest, SyncMessage, SyncParts, header_has_capability,
};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::http::{Response as HttpResponse, StatusCode};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::queue::PendingQueue;
use crate::{ClientCommand, ClientConfig, ClientEvent, SyncStatus};

const CLOSE_POLICY: u16 = 1008;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const STABLE_SESSION: Duration = Duration::from_secs(5);

/// Main connection and reconnect loop.
pub(crate) async fn run(
    config: ClientConfig,
    mut commands: mpsc::UnboundedReceiver<ClientCommand>,
    mut disconnect: watch::Receiver<bool>,
    events: mpsc::UnboundedSender<ClientEvent>,
) {
    #[cfg(feature = "tls")]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut attempt: u32 = 0;
    let mut pending = PendingQueue::default();

    loop {
        if *disconnect.borrow() {
            let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
            return;
        }
        if events
            .send(ClientEvent::Status(SyncStatus::Connecting))
            .is_err()
        {
            return;
        }

        let request = match build_request(&config) {
            Ok(req) => req,
            Err(err) => {
                let _ = events.send(ClientEvent::Error(err));
                let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                return;
            }
        };

        let connected = tokio::select! {
            _ = events.closed() => return,
            _ = wait_disconnect(&mut disconnect) => {
                let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                return;
            }
            res = tokio::time::timeout(config.connect_timeout, connect_async(request)) => res,
        };

        let (mut socket, response) = match connected {
            Ok(Ok(connected)) => connected,
            Ok(Err(WsError::Http(resp))) if resp.status() == StatusCode::UNAUTHORIZED => {
                let _ = events.send(ClientEvent::Status(SyncStatus::Unauthorized));
                return;
            }
            Ok(Err(WsError::Http(resp))) if resp.status() == StatusCode::UPGRADE_REQUIRED => {
                let _ = events.send(ClientEvent::Status(SyncStatus::UpgradeRequired));
                return;
            }
            Ok(Err(err)) => {
                let _ = events.send(ClientEvent::Error(err.to_string()));
                if !wait_backoff(
                    &config,
                    &mut attempt,
                    &mut commands,
                    &mut disconnect,
                    &mut pending,
                    &events,
                )
                .await
                {
                    return;
                }
                continue;
            }
            Err(_) => {
                let _ = events.send(ClientEvent::Error("connect timed out".into()));
                if !wait_backoff(
                    &config,
                    &mut attempt,
                    &mut commands,
                    &mut disconnect,
                    &mut pending,
                    &events,
                )
                .await
                {
                    return;
                }
                continue;
            }
        };

        let connected_at = Instant::now();
        let close_timeout = config.send_timeout.min(CLOSE_TIMEOUT);
        let (negotiated_protocol, schema_manifest) =
            parse_upgrade_response(&response, config.manifest.is_some());
        if events
            .send(ClientEvent::Connected {
                negotiated_protocol,
                schema_manifest,
            })
            .is_err()
            || events
                .send(ClientEvent::Status(SyncStatus::Connected))
                .is_err()
        {
            let _ = tokio::time::timeout(close_timeout, socket.close(None)).await;
            return;
        }

        match drive_socket(
            &mut socket,
            &config,
            schema_manifest,
            &mut commands,
            &mut disconnect,
            &mut pending,
            &events,
        )
        .await
        {
            SessionExit::Disconnected => {
                let _ = tokio::time::timeout(close_timeout, socket.close(None)).await;
                let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                return;
            }
            SessionExit::PolicyClosed => {
                let _ = events.send(ClientEvent::Status(SyncStatus::PolicyClosed));
                return;
            }
            SessionExit::Retry => {
                if connected_at.elapsed() >= STABLE_SESSION.min(config.max_backoff) {
                    attempt = 0;
                }
                if !wait_backoff(
                    &config,
                    &mut attempt,
                    &mut commands,
                    &mut disconnect,
                    &mut pending,
                    &events,
                )
                .await
                {
                    return;
                }
            }
        }
    }
}

enum SessionExit {
    Disconnected,
    PolicyClosed,
    Retry,
}

enum BinaryOutcome {
    Continue,
    ServerVersion,
    ProtocolError,
    ChannelClosed,
}

enum SendOutcome {
    Sent,
    Failed,
    Disconnected,
}

async fn wait_disconnect(disconnect: &mut watch::Receiver<bool>) {
    if *disconnect.borrow() {
        return;
    }
    let _ = disconnect.changed().await;
}

fn build_request(
    config: &ClientConfig,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    let mut request = config
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("invalid websocket url: {e}"))?;

    if !config.token.is_empty() {
        let bearer = HeaderValue::from_str(&format!("Bearer {}", config.token))
            .map_err(|e| format!("invalid bearer token: {e}"))?;
        request.headers_mut().insert(AUTHORIZATION, bearer);
    }

    let proto = HeaderValue::from_str(&config.protocol_version.to_string())
        .map_err(|e| format!("invalid protocol version header: {e}"))?;
    request.headers_mut().insert(SYNC_PROTOCOL_HEADER, proto);

    if config.manifest.is_some() {
        request.headers_mut().insert(
            SYNC_CAPABILITIES_HEADER,
            HeaderValue::from_static(SYNC_CAP_SCHEMA_MANIFEST),
        );
    }
    Ok(request)
}

fn parse_upgrade_response<T>(
    response: &HttpResponse<T>,
    requested_manifest: bool,
) -> (Option<u16>, bool) {
    let mut negotiated_protocol = None;
    for raw in response.headers().get_all(SYNC_PROTOCOL_HEADER) {
        let Some(version) = raw.to_str().ok().and_then(|v| v.trim().parse::<u16>().ok()) else {
            negotiated_protocol = None;
            break;
        };
        if let Some(prev) = negotiated_protocol
            && prev != version
        {
            negotiated_protocol = None;
            break;
        }
        negotiated_protocol = Some(version);
    }
    let schema_manifest = requested_manifest
        && response
            .headers()
            .get_all(SYNC_CAPABILITIES_HEADER)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| header_has_capability(v, SYNC_CAP_SCHEMA_MANIFEST));
    (negotiated_protocol, schema_manifest)
}

async fn drive_socket<S>(
    socket: &mut S,
    config: &ClientConfig,
    schema_manifest: bool,
    commands: &mut mpsc::UnboundedReceiver<ClientCommand>,
    disconnect: &mut watch::Receiver<bool>,
    pending: &mut PendingQueue,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> SessionExit
where
    S: futures_util::Stream<Item = Result<Message, WsError>>
        + futures_util::Sink<Message, Error = WsError>
        + Unpin,
{
    while let Some(cmd) = pending.pop_front() {
        match send_command(
            socket,
            &cmd,
            config.part_size_bytes,
            config.send_timeout,
            disconnect,
        )
        .await
        {
            SendOutcome::Sent => {}
            SendOutcome::Disconnected => return SessionExit::Disconnected,
            SendOutcome::Failed => {
                pending.push_front(cmd);
                return SessionExit::Retry;
            }
        }
    }

    let mut parts = SyncParts::default();
    let mut pending_manifest = schema_manifest
        .then_some(config.manifest.as_ref())
        .flatten();
    loop {
        tokio::select! {
            _ = events.closed() => return SessionExit::Disconnected,
            _ = wait_disconnect(disconnect) => return SessionExit::Disconnected,
            cmd = commands.recv() => match cmd {
                Some(ClientCommand::Disconnect) | None => return SessionExit::Disconnected,
                Some(cmd) => match send_command(
                    socket,
                    &cmd,
                    config.part_size_bytes,
                    config.send_timeout,
                    disconnect,
                )
                .await
                {
                    SendOutcome::Sent => {}
                    SendOutcome::Disconnected => return SessionExit::Disconnected,
                    SendOutcome::Failed => {
                        pending.push_front(cmd);
                        return SessionExit::Retry;
                    }
                },
            },
            incoming = socket.next() => match incoming {
                Some(Ok(Message::Binary(bytes))) => {
                    match handle_binary(&bytes, schema_manifest, config.max_update_bytes, &mut parts, events) {
                        BinaryOutcome::Continue => {}
                        BinaryOutcome::ServerVersion => {
                            if let Some(manifest) = pending_manifest.take() {
                                match manifest.encode_frame() {
                                    Ok(frame) => {
                                        match send_frame(
                                            socket,
                                            Message::Binary(frame.into()),
                                            config.send_timeout,
                                            disconnect,
                                        )
                                        .await
                                        {
                                            SendOutcome::Sent => {}
                                            SendOutcome::Disconnected => {
                                                return SessionExit::Disconnected;
                                            }
                                            SendOutcome::Failed => {
                                                let _ = events.send(ClientEvent::Error(
                                                    "failed to send manifest frame".into(),
                                                ));
                                                return SessionExit::Retry;
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        let _ = events.send(ClientEvent::Error(format!(
                                            "failed to encode manifest frame: {err}"
                                        )));
                                    }
                                }
                            }
                        }
                        BinaryOutcome::ProtocolError => return SessionExit::Retry,
                        BinaryOutcome::ChannelClosed => return SessionExit::Disconnected,
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(Some(frame)))) if u16::from(frame.code) == CLOSE_POLICY => {
                    return SessionExit::PolicyClosed;
                }
                Some(Ok(Message::Close(_))) | None => return SessionExit::Retry,
                Some(Ok(Message::Text(_))) => {
                    let _ = events.send(ClientEvent::Error("unexpected text frame from server".into()));
                    return SessionExit::Retry;
                }
                Some(Err(err)) => {
                    let _ = events.send(ClientEvent::Error(err.to_string()));
                    return SessionExit::Retry;
                }
                Some(Ok(Message::Frame(_))) => {}
            }
        }
    }
}

async fn send_frame<S>(
    socket: &mut S,
    message: Message,
    timeout: Duration,
    disconnect: &mut watch::Receiver<bool>,
) -> SendOutcome
where
    S: futures_util::Sink<Message, Error = WsError> + Unpin,
{
    tokio::select! {
        _ = wait_disconnect(disconnect) => SendOutcome::Disconnected,
        res = tokio::time::timeout(timeout, socket.send(message)) => match res {
            Ok(Ok(())) => SendOutcome::Sent,
            _ => SendOutcome::Failed,
        }
    }
}

async fn send_command<S>(
    socket: &mut S,
    cmd: &ClientCommand,
    part_size: usize,
    timeout: Duration,
    disconnect: &mut watch::Receiver<bool>,
) -> SendOutcome
where
    S: futures_util::Sink<Message, Error = WsError> + Unpin,
{
    let encoded = match cmd {
        ClientCommand::Version(version) => SyncMessage::Version(version.clone()).encode(),
        ClientCommand::Update(update) => SyncMessage::Update(update.clone()).encode(),
        ClientCommand::Presence(presence) => SyncMessage::Presence(presence.clone()).encode(),
        ClientCommand::Disconnect => return SendOutcome::Disconnected,
    };
    for part in SyncMessage::parts(&encoded, part_size) {
        let outcome = send_frame(socket, Message::Binary(part.into()), timeout, disconnect).await;
        if !matches!(outcome, SendOutcome::Sent) {
            return outcome;
        }
    }
    SendOutcome::Sent
}

fn emit_error(events: &mpsc::UnboundedSender<ClientEvent>, msg: String) -> BinaryOutcome {
    if events.send(ClientEvent::Error(msg)).is_ok() {
        BinaryOutcome::ProtocolError
    } else {
        BinaryOutcome::ChannelClosed
    }
}

fn handle_binary(
    bytes: &[u8],
    schema_manifest: bool,
    max_update_bytes: usize,
    parts: &mut SyncParts,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> BinaryOutcome {
    if bytes.first() == Some(&SYNC_MANIFEST_TAG) {
        if !schema_manifest {
            return emit_error(
                events,
                "received schema manifest without capability negotiation".into(),
            );
        }
        return match SchemaManifest::decode_frame(bytes) {
            Ok(Some(manifest)) => {
                if events.send(ClientEvent::RemoteManifest(manifest)).is_ok() {
                    BinaryOutcome::Continue
                } else {
                    BinaryOutcome::ChannelClosed
                }
            }
            Ok(None) => BinaryOutcome::Continue,
            Err(err) => emit_error(events, format!("invalid manifest frame: {err}")),
        };
    }

    let message = match SyncMessage::decode(bytes) {
        Ok(msg) => msg,
        Err(err) => return emit_error(events, format!("invalid sync frame: {err}")),
    };

    let joined = match parts.join(message, max_update_bytes) {
        Ok(Some(whole)) => whole,
        Ok(None) => return BinaryOutcome::Continue,
        Err(err) => return emit_error(events, format!("update receive error: {err}")),
    };

    let is_server_version = matches!(joined, SyncMessage::Version(_));
    let event = match joined {
        SyncMessage::Version(version) => ClientEvent::ServerVersion(version),
        SyncMessage::Update(update) => ClientEvent::RemoteUpdate(update),
        SyncMessage::Presence(presence) => ClientEvent::RemotePresence(presence),
        // SyncMessage::Part(_) is joined above; ignore unknown future variants.
        _ => return BinaryOutcome::Continue,
    };
    if events.send(event).is_ok() {
        if is_server_version {
            BinaryOutcome::ServerVersion
        } else {
            BinaryOutcome::Continue
        }
    } else {
        BinaryOutcome::ChannelClosed
    }
}

async fn wait_backoff(
    config: &ClientConfig,
    attempt: &mut u32,
    commands: &mut mpsc::UnboundedReceiver<ClientCommand>,
    disconnect: &mut watch::Receiver<bool>,
    pending: &mut PendingQueue,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> bool {
    if *disconnect.borrow() {
        let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
        return false;
    }
    *attempt = attempt.saturating_add(1);
    let shift = (*attempt - 1).min(16);
    let delay = config
        .initial_backoff
        .saturating_mul(1u32 << shift)
        .min(config.max_backoff);
    if events
        .send(ClientEvent::Status(SyncStatus::Reconnecting {
            attempt: *attempt,
            delay,
        }))
        .is_err()
    {
        return false;
    }
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return true,
            _ = events.closed() => return false,
            _ = wait_disconnect(disconnect) => {
                let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                return false;
            }
            cmd = commands.recv() => match cmd {
                Some(ClientCommand::Disconnect) | None => {
                    let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                    return false;
                }
                Some(cmd) => {
                    if pending.push_back(cmd) {
                        let _ = events.send(ClientEvent::Error(
                            "pending update queue full; dropped oldest update".into(),
                        ));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_binary_returns_protocol_error_on_oversized_parts_and_bad_frames() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut parts = SyncParts::default();

        // First part fits under limit of 16 bytes; second overflows.
        let p1 = SyncMessage::Part(vec![1; 10]).encode();
        let p2 = SyncMessage::Part(vec![2; 10]).encode();
        let tail = SyncMessage::Update(vec![3; 5]).encode();
        assert!(matches!(
            handle_binary(&p1, false, 16, &mut parts, &tx),
            BinaryOutcome::Continue
        ));
        assert!(matches!(
            handle_binary(&p2, false, 16, &mut parts, &tx),
            BinaryOutcome::ProtocolError
        ));
        assert!(matches!(rx.try_recv(), Ok(ClientEvent::Error(_))));
        // A fresh session starts with empty SyncParts, so trailing Update never merges with p1.
        let mut fresh = SyncParts::default();
        assert!(matches!(
            handle_binary(&tail, false, 16, &mut fresh, &tx),
            BinaryOutcome::Continue
        ));
        assert_eq!(rx.try_recv(), Ok(ClientEvent::RemoteUpdate(vec![3; 5])));

        // Unnegotiated manifest tag and malformed sync frame also trigger ProtocolError.
        assert!(matches!(
            handle_binary(&[SYNC_MANIFEST_TAG, 1, 2], false, 16, &mut fresh, &tx),
            BinaryOutcome::ProtocolError
        ));
        assert!(matches!(
            handle_binary(&[99, 1, 2], false, 16, &mut fresh, &tx),
            BinaryOutcome::ProtocolError
        ));
    }

    #[test]
    fn parse_upgrade_response_handles_multi_value_and_manifest_gating() {
        let mut resp = HttpResponse::builder().status(101).body(()).unwrap();
        let headers = resp.headers_mut();
        headers.append(SYNC_PROTOCOL_HEADER, HeaderValue::from_static("1"));
        headers.append(SYNC_CAPABILITIES_HEADER, HeaderValue::from_static("other"));
        headers.append(
            SYNC_CAPABILITIES_HEADER,
            HeaderValue::from_static(SYNC_CAP_SCHEMA_MANIFEST),
        );
        assert_eq!(parse_upgrade_response(&resp, true), (Some(1), true));
        assert_eq!(parse_upgrade_response(&resp, false), (Some(1), false));
        resp.headers_mut()
            .append(SYNC_PROTOCOL_HEADER, HeaderValue::from_static("2"));
        assert_eq!(parse_upgrade_response(&resp, true), (None, true));
    }
}
