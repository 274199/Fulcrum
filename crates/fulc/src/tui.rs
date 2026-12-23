//! T2 TUI vertical-slice runtime: real Host + crossterm event loop + agent-tui app.

use crate::args::Args;
use agent_protocol::{HostEvent, HostInfo};
use agent_tui::{
    ColorCapability, CrosstermControl, LayoutOptions, SystemClock, TerminalGuard, TerminalOptions,
    ThemeFile, ThemeMode, ThemeRenderer, TuiApp, ViewContext, detect_system_variant,
    install_panic_hook, render_app_with_context,
};
use anyhow::{Context, Result, anyhow, bail};
use crossterm::event::{Event, KeyEventKind, poll, read};
use fulcrum_host::config::{Config, LoadOptions};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::{ModelClient, ModelClientOptions};
use fulcrum_host::tools::discover_git_bash;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::stdout;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const BIN_NAME: &str = "fulc-tui";
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const TICK_INTERVAL: Duration = Duration::from_millis(50);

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

    let _log_path =
        crate::logging::init_logging(&[loaded.config.model.api_key.expose_secret().to_owned()])
            .context("failed to initialize logging")?;

    discover_git_bash(&loaded.config.runtime).context("Git Bash preflight failed")?;
    let model_client =
        ModelClient::from_config(&loaded.config.model, ModelClientOptions::default())
            .context("failed to initialize model client")?;

    let settings = HostSettings {
        project_root: loaded.project_root.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        model_name: loaded.config.model.model.clone(),
        context_window: loaded.config.model.context_window,
        model_client: Arc::new(model_client),
        agent: loaded.config.agent.clone(),
        runtime: loaded.config.runtime.clone(),
        tools: loaded.config.tools.clone(),
    };

    let mut host = spawn_host(settings);
    let ready = tokio::time::timeout(READY_TIMEOUT, host.recv())
        .await
        .map_err(|_| anyhow!("host did not become ready within {READY_TIMEOUT:?}"))?;
    let host_info = match ready {
        Some(HostEvent::HostReady { host }) => host,
        Some(other) => bail!("expected host_ready, got {}", other.kind()),
        None => bail!("host stopped before becoming ready"),
    };

    let theme_file = ThemeFile::builtin_opencode().context("failed to load builtin theme")?;
    let variant = ThemeMode::System.resolve(detect_system_variant());
    let resolved = theme_file
        .resolve(variant)
        .context("failed to resolve builtin theme")?;
    let theme = ThemeRenderer::new(resolved, ColorCapability::from_env());
    let layout_options = LayoutOptions::default();

    let mut app = TuiApp::new();
    app.apply_event(
        HostEvent::HostReady {
            host: host_info.clone(),
        },
        Instant::now(),
        &SystemClock,
    )
    .context("failed to initialize TUI state")?;

    let mut guard = TerminalGuard::enter(
        CrosstermControl,
        TerminalOptions {
            title: terminal_title(&host_info),
            mouse: false,
            restore_title: Some("Fulcrum".to_owned()),
        },
    )
    .context("failed to initialize terminal")?;
    install_panic_hook();
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))
        .context("failed to initialize ratatui terminal")?;

    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Event>();
    let stop_input = Arc::new(AtomicBool::new(false));
    let stop_thread = stop_input.clone();
    let input_thread = std::thread::spawn(move || {
        while !stop_thread.load(Ordering::SeqCst) {
            match poll(INPUT_POLL_INTERVAL) {
                Ok(true) => match read() {
                    Ok(event) => {
                        if input_tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    });

    let loop_result = run_loop(
        &mut host,
        &mut app,
        &theme,
        &layout_options,
        &mut terminal,
        &mut input_rx,
    )
    .await;

    stop_input.store(true, Ordering::SeqCst);
    let restore_result = guard.restore().context("failed to restore terminal");
    let _ = input_thread.join();
    drop(terminal);

    let host_result = if loop_result.is_ok() && app.should_quit {
        host.wait().await.context("host task failed")
    } else {
        host.shutdown().await.context("host task failed")
    };
    loop_result?;
    restore_result?;
    host_result?;
    Ok(())
}

fn terminal_title(host: &HostInfo) -> String {
    let project = std::path::Path::new(&host.cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("session");
    format!("Fulcrum · {project}")
}

async fn run_loop(
    host: &mut HostHandle,
    app: &mut TuiApp,
    theme: &ThemeRenderer,
    layout_options: &LayoutOptions,
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    input_rx: &mut mpsc::UnboundedReceiver<Event>,
) -> Result<()> {
    let mut dirty = true;
    let mut tick = tokio::time::interval(TICK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            event = host.recv() => {
                let Some(event) = event else { break; };
                app.apply_event(event, Instant::now(), &SystemClock)
                    .context("failed to reduce host event")?;
                dirty = true;
            }
            event = input_rx.recv() => {
                match event {
                    Some(Event::Key(key)) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                        let commands = app.handle_key(key, Instant::now());
                        for command in commands {
                            host.send(command).await.context("failed to send host command")?;
                        }
                        if app.should_quit {
                            break;
                        }
                        dirty = true;
                    }
                    Some(Event::Resize(_, _)) => {
                        dirty = true;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            _ = tick.tick() => {
                let now = Instant::now();
                if app.refresh_leader(now) {
                    dirty = true;
                }
                if app.state.active_turn.is_some() || app.leader_pending(now) {
                    dirty = true;
                }
            }
        }
        if dirty {
            let now = Instant::now();
            let context = ViewContext {
                prompt_text: app.prompt_text(),
                leader_pending: app.leader_pending(now),
                now: Some(now),
            };
            terminal
                .draw(|frame| {
                    render_app_with_context(frame, &app.state, theme, layout_options, &context)
                })
                .context("failed to draw TUI frame")?;
            dirty = false;
        }
    }
    Ok(())
}
