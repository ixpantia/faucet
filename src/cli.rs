use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use clap::{Parser, Subcommand};

use crate::client::{load_balancing, worker::WorkerType};

fn is_plumber(dir: &Path) -> bool {
    let plumber = dir.join("plumber.R");
    let plumber_entrypoint = dir.join("entrypoint.R");
    plumber.exists() || plumber_entrypoint.exists()
}

fn server_yml_engine(contents: &str) -> Option<&str> {
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim() != "engine" {
            continue;
        }
        let value = value.split('#').next().unwrap_or("").trim();
        let value = value.trim_matches(|c| c == '"' || c == '\'');
        return Some(value);
    }
    None
}

fn is_plumber2(dir: &Path) -> bool {
    let Ok(contents) = std::fs::read_to_string(dir.join("_server.yml")) else {
        return false;
    };
    server_yml_engine(&contents) == Some("plumber2")
}

fn is_shiny(dir: &Path) -> bool {
    let shiny_app = dir.join("app.R");
    let shiny_ui = dir.join("ui.R");
    let shiny_server = dir.join("server.R");
    shiny_app.exists() || (shiny_ui.exists() && shiny_server.exists())
}

#[derive(Debug, Clone, Copy, Default)]
struct ServerTypeArg(Option<WorkerType>);

impl clap::ValueEnum for ServerTypeArg {
    fn value_variants<'a>() -> &'a [Self] {
        static VARIANTS: [ServerTypeArg; 5] = [
            ServerTypeArg(None),
            ServerTypeArg(Some(WorkerType::Plumber)),
            ServerTypeArg(Some(WorkerType::Plumber2)),
            ServerTypeArg(Some(WorkerType::Shiny)),
            ServerTypeArg(Some(WorkerType::QuartoShiny)),
        ];
        &VARIANTS
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        match self.0 {
            None => Some(clap::builder::PossibleValue::new("auto")),
            Some(worker_type) => worker_type.to_possible_value(),
        }
    }
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, Default)]
pub enum Shutdown {
    Graceful,
    #[default]
    Immediate,
}

#[derive(Parser, Debug)]
pub struct StartArgs {
    /// The number of threads to use to handle requests.
    #[arg(short, long, env = "FAUCET_WORKERS", default_value_t = num_cpus::get())]
    pub workers: usize,

    /// The load balancing strategy to use.
    /// Defaults to `round-robin` for Plumber and `cookie-hash` for Shiny.
    #[arg(short, long, env = "FAUCET_STRATEGY", default_value = None)]
    pub strategy: Option<load_balancing::Strategy>,

    /// The type of workers to spawn.
    #[arg(short, long, env = "FAUCET_TYPE", default_value = "auto")]
    type_: ServerTypeArg,

    /// The directory to spawn workers in.
    /// Defaults to the current directory.
    #[arg(short, long, env = "FAUCET_DIR", default_value = ".")]
    pub dir: PathBuf,

    /// Argument passed on to `appDir` when running Shiny.
    #[arg(long, short, env = "FAUCET_APP_DIR", default_value = None)]
    pub app_dir: Option<String>,

    /// Quarto Shiny file path.
    #[arg(long, short, env = "FAUCET_QMD", default_value = None)]
    pub qmd: Option<PathBuf>,

    /// The maximum requests per second for the RPS autoscaler strategy.
    #[arg(long, env = "FAUCET_MAX_RPS", default_value = None)]
    pub max_rps: Option<f64>,
}

#[derive(Parser, Debug)]
pub struct RouterArgs {
    /// Router config file.
    #[arg(
        long,
        short,
        env = "FAUCET_ROUTER_CONF",
        default_value = "./frouter.toml"
    )]
    pub conf: PathBuf,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Start a simple faucet server.
    #[command(name = "start")]
    Start(StartArgs),

    /// Runs faucet in "router" mode.
    #[command(name = "router")]
    Router(RouterArgs),
}

///
/// ███████╗ █████╗ ██╗   ██╗ ██████╗███████╗████████╗
/// ██╔════╝██╔══██╗██║   ██║██╔════╝██╔════╝╚══██╔══╝
/// █████╗  ███████║██║   ██║██║     █████╗     ██║
/// ██╔══╝  ██╔══██║██║   ██║██║     ██╔══╝     ██║
/// ██║     ██║  ██║╚██████╔╝╚██████╗███████╗   ██║
/// ╚═╝     ╚═╝  ╚═╝ ╚═════╝  ╚═════╝╚══════╝   ╚═╝
/// Fast, async, and concurrent data applications.
///
#[derive(Parser)]
#[command(author, version, verbatim_doc_comment)]
pub struct Args {
    #[command(subcommand)]
    pub command: Commands,

    /// The host to bind to.
    #[arg(long, env = "FAUCET_HOST", default_value = "127.0.0.1:3838")]
    pub host: String,

    /// The IP address to extract from.
    /// Defaults to client address.
    #[arg(short, long, env = "FAUCET_IP_FROM", default_value = "client")]
    pub ip_from: load_balancing::IpExtractor,

    /// Command, path, or executable to run Rscript.
    #[arg(long, short, env = "FAUCET_RSCRIPT", default_value = "Rscript")]
    pub rscript: OsString,

    /// Command, path, or executable to run quarto.
    #[arg(long, short, env = "FAUCET_QUARTO", default_value = "quarto")]
    pub quarto: OsString,

    /// Save logs to a file. Will disable colors!
    #[arg(long, short, env = "FAUCET_LOG_FILE", default_value = None)]
    pub log_file: Option<PathBuf>,

    #[arg(long, short, env = "FAUCET_MAX_LOG_FILE_SIZE", default_value = None, value_parser = |s: &str| parse_size::parse_size(s))]
    /// The maximum size of the log file. (Ex. 10M, 1GB)
    pub max_log_file_size: Option<u64>,

    /// The strategy for shutting down faucet
    #[arg(long, env = "FAUCET_SHUTDOWN", default_value = "immediate")]
    pub shutdown: Shutdown,

    /// Maximum size of a WebSocket message. This is useful for DDOS prevention. Not set means no size limit.
    #[arg(long, env = "FAUCET_MAX_MESSAGE_SIZE", default_value = None, value_parser = |s: &str| parse_size::parse_size(s))]
    pub max_message_size: Option<u64>,
}

impl StartArgs {
    pub fn server_type(&self) -> WorkerType {
        match self.type_.0 {
            Some(worker_type) => worker_type,
            None => {
                if is_plumber2(&self.dir) {
                    WorkerType::Plumber2
                } else if is_plumber(&self.dir) {
                    WorkerType::Plumber
                } else if is_shiny(&self.dir) {
                    WorkerType::Shiny
                } else {
                    log::error!(target: "faucet", "Could not determine worker type. Please specify with --type.");
                    std::process::exit(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_yml_engine_parsing() {
        assert_eq!(Some("plumber2"), server_yml_engine("engine: plumber2\n"));
        assert_eq!(
            Some("plumber2"),
            server_yml_engine("engine: \"plumber2\"\n")
        );
        assert_eq!(
            Some("plumber2"),
            server_yml_engine("engine: plumber2 # the engine\n")
        );
        assert_eq!(Some("fiery"), server_yml_engine("engine: fiery\n"));
        assert_eq!(None, server_yml_engine("routes:\n  - api.R\n"));
        assert_eq!(
            Some("plumber2"),
            server_yml_engine("---\nengine: plumber2\nroutes:\n  - api.R\n")
        );
    }

    #[test]
    fn detects_plumber2_from_server_yml() {
        let dir = std::env::temp_dir().join(format!("faucet-cli-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("_server.yml"),
            "engine: plumber2\nroutes:\n  - api.R\n",
        )
        .unwrap();
        assert!(is_plumber2(&dir));

        std::fs::write(dir.join("_server.yml"), "engine: fiery\n").unwrap();
        assert!(!is_plumber2(&dir));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
