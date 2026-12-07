use super::cache::{connect_or_retrieve, SHINY_CONNECTION_CACHE};
use super::UpgradeInfo;
use crate::error::{FaucetError, FaucetResult};
use crate::shutdown::ShutdownSignal;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use std::time::Duration;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{
    protocol::{frame::coding::CloseCode, CloseFrame},
    Message, Utf8Bytes,
};
use uuid::Uuid;

const RECHECK_TIME: Duration = Duration::from_secs(60);
const PING_INTERVAL: Duration = Duration::from_secs(1);
const PING_INTERVAL_TIMEOUT: Duration = Duration::from_secs(30);
const PING_BYTES: Bytes = Bytes::from_static(b"Ping");

pub(super) async fn server_upgraded_io(
    upgraded: Upgraded,
    upgrade_info: UpgradeInfo,
    session_id: Uuid,
    attempt: usize,
    shutdown: &'static ShutdownSignal,
    websocket_config: &'static WebSocketConfig,
) -> FaucetResult<()> {
    // Set up the WebSocket connection with the client.
    let upgraded = TokioIo::new(upgraded);
    let upgraded_ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        upgraded,
        tokio_tungstenite::tungstenite::protocol::Role::Server,
        Some(*websocket_config),
    )
    .await;
    let (mut upgraded_tx, mut upgraded_rx) = upgraded_ws.split();

    // Attempt to retrieve a cached connection to Shiny.
    let (mut shiny_tx, mut shiny_rx) =
        match connect_or_retrieve(upgrade_info, session_id, attempt, websocket_config).await {
            Ok(pair) => pair,
            Err(e) => match e {
                FaucetError::WebSocketConnectionPurged => {
                    upgraded_tx
                        .send(Message::Close(Some(CloseFrame {
                            code: CloseCode::Normal,
                            reason: Utf8Bytes::from_static(
                                "Connection purged due to inactivity, update or error.",
                            ),
                        })))
                        .await?;
                    return Err(FaucetError::WebSocketConnectionPurged);
                }
                e => return Err(e),
            },
        };

    enum DisconnectionSource {
        Shiny,
        ClientUnexpected,
        ClientExpected,
    }

    let connection = async {
        loop {
            let ping_future = async {
                tokio::time::sleep(PING_INTERVAL).await;
                upgraded_tx.send(Message::Ping(PING_BYTES)).await
            };
            log::debug!("Waiting for message or ping timeout");
            tokio::select! {
                msg = shiny_rx.next() => {
                    match msg {
                        Some(Ok(Message::Ping(bytes))) => {
                            if shiny_tx.send(Message::Pong(bytes)).await.is_err() {
                                break DisconnectionSource::Shiny; // Shiny connection closed
                            }
                        }
                        Some(Ok(msg)) => {
                            if upgraded_tx.send(msg).await.is_err() {
                                break DisconnectionSource::ClientUnexpected; // Client connection closed
                            }
                        },
                        Some(Err(e)) => {
                            log::error!("Error sending websocket message to client: {e}");
                            break DisconnectionSource::Shiny; // Error receiving message from shiny
                        }
                        _ => break DisconnectionSource::Shiny // Recieved no data from shiny
                    }
                },
                msg = upgraded_rx.next() => {
                    log::debug!("Received msg: {msg:?}");
                    match msg {
                        // Browsers don't natively implement ping / pong from the client
                        Some(Ok(Message::Text(bytes))) if bytes.as_str() == "ping" => {
                            if upgraded_tx.send(Message::Text(Utf8Bytes::from_static("pong"))).await.is_err() {
                                break DisconnectionSource::ClientUnexpected; // Client connection closed
                            }
                        }
                        Some(Ok(Message::Close(Some(CloseFrame { code, reason })))) => {
                            match code {
                                CloseCode::Away | CloseCode::Normal => {
                                    // If the client closes the session normally
                                    // pass the message onto shiny and break
                                    if shiny_tx.send(Message::Close(Some(CloseFrame { code, reason }))).await.is_err() {
                                        break DisconnectionSource::Shiny;
                                    }
                                    break DisconnectionSource::ClientExpected // This is a graceful session end
                                }
                                _ => break DisconnectionSource::ClientUnexpected
                            }
                        }
                        Some(Ok(msg)) => {
                            if shiny_tx.send(msg).await.is_err() {
                                break DisconnectionSource::Shiny; // Shiny connection closed
                            }
                        },
                        Some(Err(e)) => {
                            log::error!("Error sending websocket message to shiny: {e}");
                            break DisconnectionSource::ClientUnexpected; // Error receiving message from client
                        }
                        _ => break DisconnectionSource::ClientUnexpected // Received no data from client
                    }
                },
                _ = ping_future => continue,
                _ = tokio::time::sleep(PING_INTERVAL_TIMEOUT) => {
                    log::debug!("Ping timeout reached for session {session_id}");
                    break DisconnectionSource::ClientUnexpected; // Did not receive ping from client
                }
            }
        }
    };

    // Wait for either the client or Shiny to disconnect.
    tokio::select! {
        disconnect_source = connection => {
            match disconnect_source {
                DisconnectionSource::ClientUnexpected => {
                    log::debug!("Client connection closed for session {session_id}.")
                },
                DisconnectionSource::ClientExpected => {
                    // If this happens that means that the client ended the session, gracefully.
                    // We should not save for reconnection
                    SHINY_CONNECTION_CACHE.remove_session(session_id).await;
                    log::debug!("Shiny connection closed for session {session_id}.");
                    return Ok(());
                }
                DisconnectionSource::Shiny => {
                    // If this happens that means shiny ended the session, immediately
                    // remove the session from the cache
                    SHINY_CONNECTION_CACHE.remove_session(session_id).await;
                    log::debug!("Shiny connection closed for session {session_id}.");
                    return Ok(());
                }

            }
        },
        _ = shutdown.wait() => {
            log::debug!("Received shutdown signal. Exiting websocket bridge.");
            return Ok(());
        }
    };

    // Getting here meant that the only possible way the session ended is if
    // the client ended the connection

    log::debug!("Client websocket connection to session {session_id} ended but the Shiny connection may still be alive. Saving for reconnection.");
    SHINY_CONNECTION_CACHE
        .put_pack(session_id, (shiny_tx, shiny_rx))
        .await;

    // Schedule a check in 30 seconds. If the connection is not in use
    tokio::select! {
        _ = tokio::time::sleep(RECHECK_TIME) => {
            let entry = SHINY_CONNECTION_CACHE.attempt_take(session_id).await;
            match entry {
                Err(_) => (),
                Ok((shiny_tx, shiny_rx)) => {
                    let mut ws = shiny_tx
                        .reunite(shiny_rx)
                        .expect("shiny_rx and tx always have the same origin.");

                    if ws
                        .close(Some(CloseFrame {
                            code: CloseCode::Abnormal,
                            reason: Utf8Bytes::default(),
                        }))
                        .await
                        .is_ok()
                    {
                        log::debug!("Closed reserved connection for session {session_id}");
                    }
                    SHINY_CONNECTION_CACHE.remove_session(session_id).await;
                }
            }
        },
        _ = shutdown.wait() => {
            log::debug!("Shutdown signaled, not running websocket cleanup for session {session_id}");
        }
    }

    Ok(())
}
