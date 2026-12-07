mod backoff;
pub mod cookie_hash;
mod hash;
mod ip_extractor;
pub mod ip_hash;
pub mod round_robin;
pub mod rps_autoscale;
mod targets;

use super::worker::WorkerConfig;
use crate::client::Client;
use crate::error::FaucetResult;
use crate::leak;
use cookie_hash::CookieHash;
use hyper::Request;
pub use ip_extractor::IpExtractor;
use std::net::IpAddr;
use std::str::FromStr;
use uuid::Uuid;

use self::ip_hash::IpHash;
use self::round_robin::RoundRobin;
use self::rps_autoscale::RpsAutoscale;

const DEFAULT_MAX_RPS: f64 = 10.0;

#[derive(Debug, Clone, Copy, clap::ValueEnum, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    #[serde(alias = "RoundRobin", alias = "round-robin")]
    RoundRobin,
    #[serde(alias = "IpHash", alias = "ip-hash")]
    IpHash,
    #[serde(alias = "CookieHash", alias = "cookie-hash")]
    CookieHash,
    #[serde(alias = "Rps")]
    Rps,
}

impl FromStr for Strategy {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "round_robin" | "round-robin" => Ok(Self::RoundRobin),
            "ip_hash" | "ip-hash" => Ok(Self::IpHash),
            "cookie_hash" | "cookie-hash" => Ok(Self::CookieHash),
            "rps" => Ok(Self::Rps),
            _ => Err("invalid strategy"),
        }
    }
}

#[derive(Clone, Copy)]
enum Backend {
    IpHash(&'static IpHash),
    RoundRobin(&'static RoundRobin),
    CookieHash(&'static CookieHash),
    Rps(&'static RpsAutoscale),
}

impl Backend {
    async fn for_ip(&self, ip: IpAddr) -> Client {
        match self {
            Backend::RoundRobin(rr) => rr.entry(ip).await,
            Backend::IpHash(ih) => ih.entry(ip).await,
            Backend::Rps(rps) => rps.entry(ip).await,
            Backend::CookieHash(_) => {
                unreachable!("cookie hash requires a session id, not an IP address")
            }
        }
    }

    async fn for_uuid(&self, uuid: Uuid) -> Client {
        match self {
            Backend::CookieHash(ch) => ch.entry(uuid).await,
            _ => unreachable!("only cookie hash accepts a session id"),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LoadBalancer {
    backend: Backend,
    extractor: IpExtractor,
}

impl LoadBalancer {
    pub async fn new(
        strategy: Strategy,
        extractor: IpExtractor,
        workers: &[&'static WorkerConfig],
        max_rps_config: Option<f64>,
    ) -> FaucetResult<Self> {
        let backend = match strategy {
            Strategy::RoundRobin => Backend::RoundRobin(leak!(RoundRobin::new(workers).await)),
            Strategy::IpHash => Backend::IpHash(leak!(IpHash::new(workers).await)),
            Strategy::CookieHash => Backend::CookieHash(leak!(CookieHash::new(workers).await)),
            Strategy::Rps => {
                let rps_value = max_rps_config.unwrap_or(DEFAULT_MAX_RPS);
                Backend::Rps(leak!(RpsAutoscale::new(workers, rps_value).await))
            }
        };
        Ok(Self { backend, extractor })
    }

    pub fn get_strategy(&self) -> Strategy {
        match self.backend {
            Backend::RoundRobin(_) => Strategy::RoundRobin,
            Backend::IpHash(_) => Strategy::IpHash,
            Backend::CookieHash(_) => Strategy::CookieHash,
            Backend::Rps(_) => Strategy::Rps,
        }
    }

    pub async fn get_client(&self, ip: IpAddr, uuid: Option<Uuid>) -> FaucetResult<Client> {
        Ok(match uuid {
            Some(uuid) => self.backend.for_uuid(uuid).await,
            None => self.backend.for_ip(ip).await,
        })
    }

    pub fn extract_ip<B>(
        &self,
        request: &Request<B>,
        socket: Option<IpAddr>,
    ) -> FaucetResult<IpAddr> {
        self.extractor.extract(request, socket)
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn test_strategy_from_str() {
        assert_eq!(
            Strategy::from_str("round_robin").unwrap(),
            Strategy::RoundRobin
        );
        assert_eq!(Strategy::from_str("ip_hash").unwrap(), Strategy::IpHash);
        assert_eq!(
            Strategy::from_str("round-robin").unwrap(),
            Strategy::RoundRobin
        );
        assert!(Strategy::from_str("invalid").is_err());
    }

    #[tokio::test]
    async fn test_load_balancer_new_round_robin() {
        let configs = Vec::new();
        let _ = LoadBalancer::new(
            Strategy::RoundRobin,
            IpExtractor::XForwardedFor,
            &configs,
            None,
        )
        .await
        .expect("failed to create load balancer");
    }

    #[tokio::test]
    async fn test_load_balancer_new_ip_hash() {
        let configs = Vec::new();
        let _ = LoadBalancer::new(Strategy::IpHash, IpExtractor::XForwardedFor, &configs, None)
            .await
            .expect("failed to create load balancer");
    }

    #[tokio::test]
    async fn test_load_balancer_extract_ip() {
        let configs = Vec::new();
        let load_balancer = LoadBalancer::new(
            Strategy::RoundRobin,
            IpExtractor::XForwardedFor,
            &configs,
            None,
        )
        .await
        .expect("failed to create load balancer");
        let request = Request::builder()
            .header("x-forwarded-for", "192.168.0.1")
            .body(())
            .unwrap();
        let ip = load_balancer
            .extract_ip(&request, Some("127.0.0.1".parse().unwrap()))
            .expect("failed to extract ip");

        assert_eq!(ip, "192.168.0.1".parse::<IpAddr>().unwrap());
    }

    #[tokio::test]
    async fn test_load_balancer_get_client() {
        use crate::client::ExtractSocketAddr;
        let configs: [&'static WorkerConfig; 2] = [
            &*Box::leak(Box::new(WorkerConfig::dummy(
                "test",
                "127.0.0.1:9999",
                true,
            ))),
            &*Box::leak(Box::new(WorkerConfig::dummy(
                "test",
                "127.0.0.1:9998",
                true,
            ))),
        ];
        let load_balancer = LoadBalancer::new(
            Strategy::RoundRobin,
            IpExtractor::XForwardedFor,
            &configs,
            None,
        )
        .await
        .expect("failed to create load balancer");
        let ip = "192.168.0.1".parse().unwrap();
        let client = load_balancer
            .get_client(ip, None)
            .await
            .expect("failed to get client");
        assert_eq!(client.socket_addr(), "127.0.0.1:9999".parse().unwrap());

        let client = load_balancer
            .get_client(ip, None)
            .await
            .expect("failed to get client");

        assert_eq!(client.socket_addr(), "127.0.0.1:9998".parse().unwrap());

        for config in configs.iter() {
            config.wait_until_done().await;
        }
    }

    #[tokio::test]
    async fn test_copy_load_balancer() {
        let configs = Vec::new();
        let load_balancer = LoadBalancer::new(
            Strategy::RoundRobin,
            IpExtractor::XForwardedFor,
            &configs,
            None,
        )
        .await
        .expect("failed to create load balancer");
        let copied = load_balancer;
        assert_eq!(copied.get_strategy(), load_balancer.get_strategy());
    }
}
