//! Temporary headless developer client for the host skeleton.

use crate::args::Args;
use agent_protocol::{HostEvent, HostInfo};
use anyhow::{Context, Result, anyhow, bail};
use fulcrum_host::config::{Config, LoadOptions, LoadedConfig};
use fulcrum_host::host::spawn_host;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tracing_subscriber::EnvFilter;

pub const BIN_NAME: &str = "fulc-headless";
const READY_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn run(args: Args) -> Result<()> {
    let invocation_dir =
        std::env::current_dir().context("failed to determine current directory")?;
    let env_api_key = std::env::var("FULCRUM_API_KEY").ok();
    let loaded = Config::load(&LoadOptions {
        invocation_dir,
        cwd: args.cwd,
        config: args.config,
        env_api_key,
        user_config_dir: None,
    })
    .context("failed to load configuration")?;

    init_tracing()?;

    let info = HostInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        cwd: friendly_path(&loaded.project_root),
        model: loaded.config.model.model.clone(),
        context_window: loaded.config.model.context_window,
    };

    let mut host = spawn_host(info);
    let ready = tokio::time::timeout(READY_TIMEOUT, host.recv())
        .await
        .map_err(|_| anyhow!("host did not become ready within {READY_TIMEOUT:?}"))?;

    let event_info = match ready {
        Some(HostEvent::HostReady { host }) => host,
        Some(other) => bail!("expected host_ready, got {}", other.kind()),
        None => bail!("host stopped before becoming ready"),
    };
    print_ready(&event_info, &loaded);

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut host_stopped_unexpectedly = false;

    loop {
        tokio::select! {
            line = lines.next_line() => {
                match line.context("failed to read stdin")? {
                    Some(line) => {
                        let command = line.trim();
                        if command.is_empty() {
                            continue;
                        }
                        if command.eq_ignore_ascii_case("quit") {
                            break;
                        }
                        println!("I0 headless only supports 'quit' for now; the Agent Loop lands in I4.");
                    }
                    None => break,
                }
            }
            event = host.recv() => {
                match event {
                    Some(event) => tracing::debug!(event = event.kind(), "host event has no I0 headless rendering"),
                    None => {
                        host_stopped_unexpectedly = true;
                        break;
                    }
                }
            }
        }
    }

    let shutdown_result = host.shutdown().await;
    if host_stopped_unexpectedly {
        bail!("host stopped before shutdown was requested");
    }
    shutdown_result.context("host task failed")?;
    Ok(())
}

fn init_tracing() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init()
        .map_err(|error| anyhow!("failed to initialize logging: {error}"))
}

fn print_ready(info: &HostInfo, loaded: &LoadedConfig) {
    println!("host_ready");
    println!("  version: {}", info.version);
    println!("  model: {}", info.model);
    println!("  context_window: {}", info.context_window);
    println!("  cwd: {}", info.cwd);
    println!(
        "  config: {} ({})",
        friendly_path(loaded.source.path()),
        loaded.source.kind()
    );
    println!();
    println!(
        "Headless I0 skeleton: the Agent Loop is not implemented yet. Type 'quit' or send EOF to exit."
    );
}

fn friendly_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}
