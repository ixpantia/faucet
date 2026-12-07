use std::pin::pin;

use hyper::{body::Incoming, server::conn::http1, service::service_fn, Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use crate::{
    client::ExclusiveBody,
    error::{FaucetError, FaucetResult},
    server::onion::Service,
    shutdown::ShutdownSignal,
};

/// Accept connections and proxy them through `service` until shutdown.
///
/// Both `start` and `router` mode use the same connection loop and shutdown
/// semantics. If accepting a connection fails, shutdown is signalled so worker
/// tasks stop instead of waiting forever for a signal that will never arrive.
pub(crate) async fn serve<S>(
    listener: TcpListener,
    service: S,
    shutdown: &'static ShutdownSignal,
) -> FaucetResult<()>
where
    S: Service<Request<Incoming>, Response = Response<ExclusiveBody>, Error = FaucetError>
        + Clone
        + Send
        + Sync
        + 'static,
{
    let main_loop = || async {
        loop {
            match listener.accept().await {
                Err(e) => {
                    log::error!(target: "faucet", "Unable to accept TCP connection: {e}");
                    return Err(FaucetError::Io(e));
                }
                Ok((tcp, client_addr)) => {
                    let tcp = TokioIo::new(tcp);
                    log::debug!(target: "faucet", "Accepted TCP connection from {client_addr}");

                    let service = service.clone();

                    tokio::task::spawn(async move {
                        let mut conn = http1::Builder::new()
                            .half_close(true)
                            .serve_connection(
                                tcp,
                                service_fn(|req: Request<Incoming>| {
                                    service.call(req, Some(client_addr.ip()))
                                }),
                            )
                            .with_upgrades();

                        let conn = pin!(&mut conn);

                        tokio::select! {
                            result = conn => {
                                if let Err(e) = result {
                                    log::error!(target: "faucet", "Connection error: {e:?}");
                                }
                            }
                            _ = shutdown.wait() => ()
                        }
                    });
                }
            }
        }
    };

    tokio::select! {
        _ = shutdown.wait() => Ok(()),
        result = main_loop() => {
            shutdown.shutdown();
            result
        }
    }
}
