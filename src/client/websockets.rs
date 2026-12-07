mod bridge;
mod cache;
#[cfg(test)]
mod tests;

use super::{pool::ExtractSocketAddr, Client, ExclusiveBody};
use crate::{
    error::{BadRequestReason, FaucetError, FaucetResult},
    global_conn::{add_connection, remove_connection},
    shutdown::ShutdownSignal,
};
use base64::Engine;
use bridge::server_upgraded_io;
use hyper::{
    header::UPGRADE,
    http::{uri::PathAndQuery, HeaderValue},
    HeaderMap, Request, Response, StatusCode, Uri,
};
use sha1::{Digest, Sha1};
use std::{net::SocketAddr, str::FromStr};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use uuid::Uuid;

pub(super) struct UpgradeInfo {
    pub(super) headers: HeaderMap,
    pub(super) uri: Uri,
}

impl UpgradeInfo {
    fn new<ReqBody>(req: &Request<ReqBody>, socket_addr: SocketAddr) -> FaucetResult<Self> {
        let headers = req.headers().clone();
        let uri = build_uri(socket_addr, req.uri().path_and_query())?;
        Ok(Self { headers, uri })
    }
}

const SEC_WEBSOCKET_APPEND: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const SEC_WEBSOCKET_KEY: &str = "Sec-WebSocket-Key";
const SEC_WEBSOCKET_ACCEPT: &str = "Sec-WebSocket-Accept";

fn calculate_sec_websocket_accept<'buffer>(key: &[u8], buffer: &'buffer mut [u8]) -> &'buffer [u8] {
    let mut hasher = Sha1::new();
    hasher.update(key);
    hasher.update(SEC_WEBSOCKET_APPEND);
    let len = base64::engine::general_purpose::STANDARD
        .encode_slice(hasher.finalize(), buffer)
        .expect("Should always write the internal buffer");
    &buffer[..len]
}

fn build_uri(socket_addr: SocketAddr, path: Option<&PathAndQuery>) -> FaucetResult<Uri> {
    let mut uri_builder = Uri::builder()
        .scheme("ws")
        .authority(socket_addr.to_string());
    match path {
        Some(path) => uri_builder = uri_builder.path_and_query(path.clone()),
        None => uri_builder = uri_builder.path_and_query("/"),
    }
    Ok(uri_builder.build()?)
}

pub enum UpgradeStatus<ReqBody> {
    Upgraded(Response<ExclusiveBody>),
    NotUpgraded(Request<ReqBody>),
}

const SESSION_ID_QUERY: &str = "sessionId";

/// zero allocation case insensitive ascii compare
fn case_insensitive_eq(this: &str, that: &str) -> bool {
    if this.len() != that.len() {
        return false;
    }
    this.bytes()
        .zip(that.bytes())
        .all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

async fn upgrade_connection_from_request<ReqBody>(
    mut req: Request<ReqBody>,
    client: impl ExtractSocketAddr,
    shutdown: &'static ShutdownSignal,
    websocket_config: &'static WebSocketConfig,
) -> FaucetResult<()> {
    // Extract sessionId query parameter
    let query = req.uri().query().ok_or(FaucetError::BadRequest(
        BadRequestReason::MissingQueryParam("Unable to parse query params"),
    ))?;

    let mut session_id: Option<Uuid> = None;
    let mut attempt: Option<usize> = None;

    url::form_urlencoded::parse(query.as_bytes()).for_each(|(key, value)| {
        if case_insensitive_eq(&key, SESSION_ID_QUERY) {
            session_id = Uuid::from_str(&value).ok();
        } else if case_insensitive_eq(&key, "attempt") {
            attempt = value.parse::<usize>().ok();
        }
    });

    let session_id = session_id.ok_or(FaucetError::BadRequest(
        BadRequestReason::MissingQueryParam("sessionId"),
    ))?;

    let attempt = attempt.ok_or(FaucetError::BadRequest(
        BadRequestReason::MissingQueryParam("attempt"),
    ))?;

    let upgrade_info = UpgradeInfo::new(&req, client.socket_addr())?;
    let upgraded = hyper::upgrade::on(&mut req).await?;
    server_upgraded_io(
        upgraded,
        upgrade_info,
        session_id,
        attempt,
        shutdown,
        websocket_config,
    )
    .await?;
    Ok(())
}

async fn init_upgrade<ReqBody: Send + Sync + 'static>(
    req: Request<ReqBody>,
    client: impl ExtractSocketAddr + Send + Sync + 'static,
    shutdown: &'static ShutdownSignal,
    websocket_config: &'static WebSocketConfig,
) -> FaucetResult<Response<ExclusiveBody>> {
    let mut res = Response::new(ExclusiveBody::empty());
    let sec_websocket_key = req
        .headers()
        .get(SEC_WEBSOCKET_KEY)
        .cloned()
        .ok_or(FaucetError::no_sec_web_socket_key())?;
    tokio::task::spawn(async move {
        add_connection();
        if let Err(e) =
            upgrade_connection_from_request(req, client, shutdown, websocket_config).await
        {
            log::error!(target: "faucet", "upgrade error: {e:?}");
        }
        remove_connection();
    });
    *res.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    res.headers_mut()
        .insert(UPGRADE, HeaderValue::from_static("websocket"));
    res.headers_mut().insert(
        hyper::header::CONNECTION,
        HeaderValue::from_static("Upgrade"),
    );
    let mut buffer = [0u8; 32];
    res.headers_mut().insert(
        SEC_WEBSOCKET_ACCEPT,
        HeaderValue::from_bytes(calculate_sec_websocket_accept(
            sec_websocket_key.as_bytes(),
            &mut buffer,
        ))?,
    );
    Ok(res)
}

#[inline(always)]
async fn attempt_upgrade<ReqBody: Send + Sync + 'static>(
    req: Request<ReqBody>,
    client: impl ExtractSocketAddr + Send + Sync + 'static,
    shutdown: &'static ShutdownSignal,
    websocket_config: &'static WebSocketConfig,
) -> FaucetResult<UpgradeStatus<ReqBody>> {
    if req.headers().contains_key(UPGRADE) {
        return Ok(UpgradeStatus::Upgraded(
            init_upgrade(req, client, shutdown, websocket_config).await?,
        ));
    }
    Ok(UpgradeStatus::NotUpgraded(req))
}

impl Client {
    pub async fn attempt_upgrade<ReqBody>(
        &self,
        req: Request<ReqBody>,
        shutdown: &'static ShutdownSignal,
        websocket_config: &'static WebSocketConfig,
    ) -> FaucetResult<UpgradeStatus<ReqBody>>
    where
        ReqBody: Send + Sync + 'static,
    {
        attempt_upgrade(req, self.clone(), shutdown, websocket_config).await
    }
}
