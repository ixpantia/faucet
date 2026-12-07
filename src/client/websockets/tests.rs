use crate::{leak, networking::get_available_socket, shutdown::ShutdownSignal};

use super::*;
use uuid::Uuid;

#[test]
fn test_insensitive_compare() {
    let session_id = "sessionid";
    assert!(case_insensitive_eq(session_id, SESSION_ID_QUERY));
}

#[test]
fn test_calculate_sec_websocket_accept() {
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let mut buffer = [0u8; 32];
    let accept = calculate_sec_websocket_accept(key.as_bytes(), &mut buffer);
    assert_eq!(accept, b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn test_build_uri() {
    let socket_addr = "127.0.0.1:8000".parse().unwrap();
    let path_and_query = "/websocket".parse().unwrap();
    let path = Some(&path_and_query);
    let result = build_uri(socket_addr, path).unwrap();
    assert_eq!(result, "ws://127.0.0.1:8000/websocket");
}

#[test]
fn build_uri_no_path() {
    let socket_addr = "127.0.0.1:8000".parse().unwrap();
    let path = None;
    let result = build_uri(socket_addr, path).unwrap();
    assert_eq!(result, "ws://127.0.0.1:8000");
}

#[tokio::test]
async fn test_init_upgrade_from_request() {
    struct MockClient {
        socket_addr: SocketAddr,
    }

    impl ExtractSocketAddr for MockClient {
        fn socket_addr(&self) -> SocketAddr {
            self.socket_addr
        }
    }

    let websocket_config = leak!(WebSocketConfig::default());

    let socket_addr = get_available_socket(20).await.unwrap();

    let client = MockClient { socket_addr };

    let server = tokio::spawn(async move {
        dummy_websocket_server::run(socket_addr).await.unwrap();
    });

    let uri = Uri::builder()
        .scheme("http")
        .authority(socket_addr.to_string().as_str())
        .path_and_query(format!("/?{}={}", SESSION_ID_QUERY, Uuid::now_v7()))
        .build()
        .unwrap();

    let req = Request::builder()
        .uri(uri.clone())
        .header(UPGRADE, "websocket")
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(())
        .unwrap();

    let shutdown = leak!(ShutdownSignal::new());
    let result = init_upgrade(req, client, shutdown, websocket_config)
        .await
        .unwrap();

    server.abort();

    assert_eq!(result.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(
        result.headers().get(UPGRADE).unwrap(),
        HeaderValue::from_static("websocket")
    );
    assert_eq!(
        result.headers().get(SEC_WEBSOCKET_ACCEPT).unwrap(),
        HeaderValue::from_static("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
    );
    assert_eq!(
        result.headers().get(hyper::header::CONNECTION).unwrap(),
        HeaderValue::from_static("Upgrade")
    );
}

#[tokio::test]
async fn test_init_upgrade_from_request_no_sec_key() {
    struct MockClient {
        socket_addr: SocketAddr,
    }

    impl ExtractSocketAddr for MockClient {
        fn socket_addr(&self) -> SocketAddr {
            self.socket_addr
        }
    }

    let websocket_config = leak!(WebSocketConfig::default());

    let socket_addr = get_available_socket(20).await.unwrap();

    let client = MockClient { socket_addr };

    let server = tokio::spawn(async move {
        dummy_websocket_server::run(socket_addr).await.unwrap();
    });

    let uri = Uri::builder()
        .scheme("http")
        .authority(socket_addr.to_string().as_str())
        .path_and_query(format!("/?{}={}", SESSION_ID_QUERY, Uuid::now_v7()))
        .build()
        .unwrap();

    let req = Request::builder()
        .uri(uri.clone())
        .header(UPGRADE, "websocket")
        .body(())
        .unwrap();

    let shutdown = leak!(ShutdownSignal::new());
    let result = init_upgrade(req, client, shutdown, websocket_config).await;

    server.abort();

    assert!(result.is_err());
}

#[tokio::test]
async fn test_attempt_upgrade_no_upgrade_header() {
    struct MockClient {
        socket_addr: SocketAddr,
    }

    impl ExtractSocketAddr for MockClient {
        fn socket_addr(&self) -> SocketAddr {
            self.socket_addr
        }
    }

    let socket_addr = get_available_socket(20).await.unwrap();
    let websocket_config = leak!(WebSocketConfig::default());

    let client = MockClient { socket_addr };

    let server = tokio::spawn(async move {
        dummy_websocket_server::run(socket_addr).await.unwrap();
    });

    let uri = Uri::builder()
        .scheme("http")
        .authority(socket_addr.to_string().as_str())
        .path_and_query("/")
        .build()
        .unwrap();

    let req = Request::builder()
        .uri(uri)
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(())
        .unwrap();

    let shutdown = leak!(ShutdownSignal::new());
    let result = attempt_upgrade(req, client, shutdown, websocket_config)
        .await
        .unwrap();

    server.abort();

    match result {
        UpgradeStatus::NotUpgraded(_) => {}
        _ => panic!("Expected NotUpgraded"),
    }
}

#[tokio::test]
async fn test_attempt_upgrade_with_upgrade_header() {
    struct MockClient {
        socket_addr: SocketAddr,
    }

    impl ExtractSocketAddr for MockClient {
        fn socket_addr(&self) -> SocketAddr {
            self.socket_addr
        }
    }

    let websocket_config = leak!(WebSocketConfig::default());

    let socket_addr = get_available_socket(20).await.unwrap();

    let client = MockClient { socket_addr };

    let server = tokio::spawn(async move {
        dummy_websocket_server::run(socket_addr).await.unwrap();
    });

    let uri = Uri::builder()
        .scheme("http")
        .authority(socket_addr.to_string().as_str())
        .path_and_query(format!("/?{}={}", SESSION_ID_QUERY, Uuid::now_v7()))
        .build()
        .unwrap();

    let req = Request::builder()
        .uri(uri)
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header(UPGRADE, "websocket")
        .body(())
        .unwrap();

    let shutdown = leak!(ShutdownSignal::new());
    let result = attempt_upgrade(req, client, shutdown, websocket_config)
        .await
        .unwrap();

    server.abort();

    match result {
        UpgradeStatus::Upgraded(res) => {
            assert_eq!(res.status(), StatusCode::SWITCHING_PROTOCOLS);
            assert_eq!(
                res.headers().get(UPGRADE).unwrap(),
                HeaderValue::from_static("websocket")
            );
            assert_eq!(
                res.headers().get(SEC_WEBSOCKET_ACCEPT).unwrap(),
                HeaderValue::from_static("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
            );
            assert_eq!(
                res.headers().get(hyper::header::CONNECTION).unwrap(),
                HeaderValue::from_static("Upgrade")
            );
        }
        _ => panic!("Expected Upgraded"),
    }
}

mod dummy_websocket_server {
    use std::{io::Error, net::SocketAddr};

    use futures_util::{future, StreamExt, TryStreamExt};
    use log::info;
    use tokio::net::{TcpListener, TcpStream};

    pub async fn run(addr: SocketAddr) -> Result<(), Error> {
        // Create the event loop and TCP listener we'll accept connections on.
        let try_socket = TcpListener::bind(&addr).await;
        let listener = try_socket.expect("Failed to bind");
        info!("Listening on: {addr}");

        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(accept_connection(stream));
        }

        Ok(())
    }

    async fn accept_connection(stream: TcpStream) {
        let addr = stream
            .peer_addr()
            .expect("connected streams should have a peer address");
        info!("Peer address: {addr}");

        let ws_stream = tokio_tungstenite::accept_async(stream)
            .await
            .expect("Error during the websocket handshake occurred");

        info!("New WebSocket connection: {addr}");

        let (write, read) = ws_stream.split();
        // We should not forward messages other than text or binary.
        read.try_filter(|msg| future::ready(msg.is_text() || msg.is_binary()))
            .forward(write)
            .await
            .expect("Failed to forward messages")
    }
}
