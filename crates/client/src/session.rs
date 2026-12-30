//! Background WebSocket session loop with Option C upgrade negotiation,
//! `SyncParts` framing, and exponential backoff reconnects.

use futures_util::{SinkExt, StreamExt};
use lotype_core::{
    SYNC_CAP_SCHEMA_MANIFEST, SYNC_CAPABILITIES_HEADER, SYNC_MANIFEST_TAG, SYNC_PROTOCOL_HEADER,
    SchemaManifest, SyncMessage, SyncParts, header_has_capability,
};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::http::{Response as HttpResponse, StatusCode};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::{ClientCommand, ClientConfig, ClientEvent, SyncStatus};

const CLOSE_POLICY: u16 = 1008;

/// Main connection and reconnect loop.
pub(crate) async fn run(
    config: ClientConfig,
    mut commands: mpsc::UnboundedReceiver<ClientCommand>,
    events: mpsc::UnboundedSender<ClientEvent>,
) {
    let mut attempt: u32 = 0;

    loop {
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

        let (mut socket, response) = match connect_async(request).await {
            Ok(connected) => connected,
            Err(WsError::Http(resp)) if resp.status() == StatusCode::UNAUTHORIZED => {
                let _ = events.send(ClientEvent::Status(SyncStatus::Unauthorized));
                return;
            }
            Err(WsError::Http(resp)) if resp.status() == StatusCode::UPGRADE_REQUIRED => {
                let _ = events.send(ClientEvent::Status(SyncStatus::UpgradeRequired));
                return;
            }
            Err(err) => {
                let _ = events.send(ClientEvent::Error(err.to_string()));
                if !wait_backoff(&config, &mut attempt, &mut commands, &events).await {
                    return;
                }
                continue;
            }
        };

        attempt = 0;
        let (negotiated_protocol, schema_manifest) = parse_upgrade_response(&response);
        let _ = events.send(ClientEvent::Connected {
            negotiated_protocol,
            schema_manifest,
        });
        let _ = events.send(ClientEvent::Status(SyncStatus::Connected));

        if schema_manifest
            && let Some(manifest) = &config.manifest
            && let Ok(frame) = manifest.encode_frame()
            && socket.send(Message::Binary(frame.into())).await.is_err()
        {
            if !wait_backoff(&config, &mut attempt, &mut commands, &events).await {
                return;
            }
            continue;
        }

        match drive_socket(
            &mut socket,
            &config,
            schema_manifest,
            &mut commands,
            &events,
        )
        .await
        {
            SessionExit::Disconnected => {
                let _ = socket.close(None).await;
                let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                return;
            }
            SessionExit::PolicyClosed => {
                let _ = events.send(ClientEvent::Status(SyncStatus::PolicyClosed));
                return;
            }
            SessionExit::Retry => {
                if !wait_backoff(&config, &mut attempt, &mut commands, &events).await {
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

fn parse_upgrade_response<T>(response: &HttpResponse<T>) -> (Option<u16>, bool) {
    let negotiated_protocol = response
        .headers()
        .get(SYNC_PROTOCOL_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u16>().ok());
    let schema_manifest = response
        .headers()
        .get(SYNC_CAPABILITIES_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| header_has_capability(v, SYNC_CAP_SCHEMA_MANIFEST));
    (negotiated_protocol, schema_manifest)
}

async fn drive_socket<S>(
    socket: &mut S,
    config: &ClientConfig,
    schema_manifest: bool,
    commands: &mut mpsc::UnboundedReceiver<ClientCommand>,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> SessionExit
where
    S: futures_util::Stream<Item = Result<Message, WsError>>
        + futures_util::Sink<Message, Error = WsError>
        + Unpin,
{
    let mut parts = SyncParts::default();
    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd {
                Some(ClientCommand::Disconnect) | None => return SessionExit::Disconnected,
                Some(cmd) => {
                    if !send_command(socket, cmd, config.part_size_bytes).await {
                        return SessionExit::Retry;
                    }
                }
            },
            incoming = socket.next() => match incoming {
                Some(Ok(Message::Binary(bytes))) => {
                    if !handle_binary(&bytes, schema_manifest, config.max_update_bytes, &mut parts, events) {
                        return SessionExit::Disconnected;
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

async fn send_command<S>(socket: &mut S, cmd: ClientCommand, part_size: usize) -> bool
where
    S: futures_util::Sink<Message, Error = WsError> + Unpin,
{
    let encoded = match cmd {
        ClientCommand::Version(version) => SyncMessage::Version(version).encode(),
        ClientCommand::Update(update) => SyncMessage::Update(update).encode(),
        ClientCommand::Presence(presence) => SyncMessage::Presence(presence).encode(),
        ClientCommand::Disconnect => return false,
    };
    for part in SyncMessage::parts(&encoded, part_size) {
        if socket.send(Message::Binary(part.into())).await.is_err() {
            return false;
        }
    }
    true
}

fn handle_binary(
    bytes: &[u8],
    schema_manifest: bool,
    max_update_bytes: usize,
    parts: &mut SyncParts,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> bool {
    if bytes.first() == Some(&SYNC_MANIFEST_TAG) {
        if !schema_manifest {
            return events
                .send(ClientEvent::Error(
                    "received schema manifest without capability negotiation".into(),
                ))
                .is_ok();
        }
        return match SchemaManifest::decode_frame(bytes) {
            Ok(Some(manifest)) => events.send(ClientEvent::RemoteManifest(manifest)).is_ok(),
            Ok(None) => true,
            Err(err) => events
                .send(ClientEvent::Error(format!("invalid manifest frame: {err}")))
                .is_ok(),
        };
    }

    let message = match SyncMessage::decode(bytes) {
        Ok(msg) => msg,
        Err(err) => {
            return events
                .send(ClientEvent::Error(format!("invalid sync frame: {err}")))
                .is_ok();
        }
    };

    let joined = match parts.join(message, max_update_bytes) {
        Ok(Some(whole)) => whole,
        Ok(None) => return true,
        Err(err) => {
            return events
                .send(ClientEvent::Error(format!("update receive error: {err}")))
                .is_ok();
        }
    };

    let event = match joined {
        SyncMessage::Version(version) => ClientEvent::ServerVersion(version),
        SyncMessage::Update(update) => ClientEvent::RemoteUpdate(update),
        SyncMessage::Presence(presence) => ClientEvent::RemotePresence(presence),
        SyncMessage::Part(_) => return true,
    };
    events.send(event).is_ok()
}

async fn wait_backoff(
    config: &ClientConfig,
    attempt: &mut u32,
    commands: &mut mpsc::UnboundedReceiver<ClientCommand>,
    events: &mpsc::UnboundedSender<ClientEvent>,
) -> bool {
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
            cmd = commands.recv() => {
                if matches!(cmd, Some(ClientCommand::Disconnect) | None) {
                    let _ = events.send(ClientEvent::Status(SyncStatus::Disconnected));
                    return false;
                }
            }
        }
    }
}
