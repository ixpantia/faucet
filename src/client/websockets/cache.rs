use super::UpgradeInfo;
use crate::error::{FaucetError, FaucetResult};
use futures_util::StreamExt;
use hyper::{http::HeaderValue, Request};
use std::{collections::HashMap, future::Future, sync::LazyLock};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use uuid::Uuid;

// We want to keep the shiny tx and rx in memory in case the upgraded connection is dropped. If the user reconnect we want to immediately
// re establish the connection back to shiny

pub(super) type ConnectionPair = (
    futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        tokio_tungstenite::tungstenite::Message,
    >,
    futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
);

#[derive(Default)]
struct ConnectionInstance {
    access_count: usize,
    pair: Option<ConnectionPair>,
}

impl ConnectionInstance {
    fn take(&mut self) -> FaucetResult<ConnectionPair> {
        self.pair.take().ok_or(FaucetError::WebSocketConnectionPurged).inspect(|_| {
            self.access_count += 1;
        })
    }
    fn put_back(&mut self, pair: ConnectionPair) {
        self.access_count += 1;
        self.pair = Some(pair);
    }
}

struct ConnectionManagerInner {
    map: HashMap<Uuid, ConnectionInstance>,
}

pub(super) struct ConnectionManager {
    inner: Mutex<ConnectionManagerInner>,
}

impl ConnectionManager {
    fn new() -> Self {
        ConnectionManager {
            inner: Mutex::new(ConnectionManagerInner {
                map: HashMap::new(),
            }),
        }
    }
    async fn initialize_if_not(
        &self,
        session_id: Uuid,
        attempt: usize,
        init: impl Future<Output = FaucetResult<ConnectionPair>>,
    ) -> Option<FaucetResult<ConnectionPair>> {
        {
            let mut inner = self.inner.lock().await;
            let entry = inner.map.entry(session_id).or_default();
            if entry.access_count != 0 {
                return None;
            }
            if attempt > 0 {
                return Some(Err(FaucetError::WebSocketConnectionPurged));
            }

            entry.access_count += 1;
        }
        let connection_pair = match init.await {
            Ok(connection_pair) => connection_pair,
            Err(e) => return Some(Err(e)),
        };
        Some(Ok(connection_pair))
    }
    pub(super) async fn attempt_take(&self, session_id: Uuid) -> FaucetResult<ConnectionPair> {
        match self.inner.try_lock() {
            Ok(mut inner) => {
                let instance = inner.map.entry(session_id).or_default();

                if instance.access_count % 2 == 0 {
                    return instance.take();
                }

                Err(FaucetError::WebSocketConnectionInUse)
            }
            _ => Err(FaucetError::WebSocketConnectionInUse),
        }
    }
    pub(super) async fn put_pack(&self, session_id: Uuid, pair: ConnectionPair) {
        let mut inner = self.inner.lock().await;
        if let Some(instance) = inner.map.get_mut(&session_id) {
            instance.put_back(pair);
        }
    }
    pub(super) async fn remove_session(&self, session_id: Uuid) {
        self.inner.lock().await.map.remove(&session_id);
    }
}

// Cache of Shiny connections keyed by session ID. This keeps a Shiny connection
// alive while the client reconnects.
pub(super) static SHINY_CONNECTION_CACHE: LazyLock<ConnectionManager> =
    LazyLock::new(ConnectionManager::new);

async fn connect_to_worker(
    mut upgrade_info: UpgradeInfo,
    session_id: Uuid,
    config: &'static WebSocketConfig,
) -> FaucetResult<ConnectionPair> {
    let mut request = Request::builder().uri(upgrade_info.uri).body(())?;
    upgrade_info.headers.append(
        "FAUCET_SESSION_ID",
        HeaderValue::from_str(&session_id.to_string())
            .expect("Unable to set Session ID as header. This is a bug. please report it!"),
    );
    *request.headers_mut() = upgrade_info.headers;
    let (shiny_ws, _) =
        tokio_tungstenite::connect_async_with_config(request, Some(*config), false).await?;
    Ok(shiny_ws.split())
}

pub(super) async fn connect_or_retrieve(
    upgrade_info: UpgradeInfo,
    session_id: Uuid,
    attempt: usize,
    config: &'static WebSocketConfig,
) -> FaucetResult<ConnectionPair> {
    let init_pair = SHINY_CONNECTION_CACHE
        .initialize_if_not(
            session_id,
            attempt,
            connect_to_worker(upgrade_info, session_id, config),
        )
        .await;

    match init_pair {
        None => {
            // This means that the connection has already been initialized
            // in the past
            match SHINY_CONNECTION_CACHE.attempt_take(session_id).await {
                Ok(con) => Ok(con),
                Err(e) => FaucetResult::Err(e),
            }
        }
        Some(init_pair_res) => init_pair_res,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn attempt_take_missing_pair_returns_purged() {
        let manager = ConnectionManager::new();
        let err = manager.attempt_take(Uuid::nil()).await.unwrap_err();
        assert!(matches!(err, FaucetError::WebSocketConnectionPurged));
    }

    #[test]
    fn take_without_pair_returns_purged() {
        let mut instance = ConnectionInstance::default();
        assert!(matches!(
            instance.take().unwrap_err(),
            FaucetError::WebSocketConnectionPurged
        ));
        assert_eq!(instance.access_count, 0);
    }
}
