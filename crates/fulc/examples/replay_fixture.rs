//! Developer-only fixture replay: parses a protocol v1 scenario and prints its event stream.
//!
//! Usage: `cargo run -p fulc --example replay_fixture -- path/to/scenario.json`

use agent_protocol::{HostCommand, HostEvent};
use std::path::PathBuf;

fn main() {
    let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: replay_fixture <scenario.json>");
        std::process::exit(2);
    };
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) => {
            eprintln!("failed to read {}: {error}", path.display());
            std::process::exit(1);
        }
    };
    let fixture: serde_json::Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("invalid fixture JSON: {error}");
            std::process::exit(1);
        }
    };
    println!(
        "fixture: {} (protocol v{})",
        fixture["name"].as_str().unwrap_or("unnamed"),
        fixture["version"].as_u64().unwrap_or(0)
    );
    if let Some(commands) = fixture["commands"].as_array() {
        for (index, command) in commands.iter().enumerate() {
            match serde_json::from_value::<HostCommand>(command.clone()) {
                Ok(command) => println!("command {index}: {}", command.kind()),
                Err(error) => {
                    eprintln!("invalid command {index}: {error}");
                    std::process::exit(1);
                }
            }
        }
    }
    let Some(events) = fixture["events"].as_array() else {
        eprintln!("fixture has no events array");
        std::process::exit(1);
    };
    for (index, event) in events.iter().enumerate() {
        match serde_json::from_value::<HostEvent>(event.clone()) {
            Ok(event) => println!("event {index}: {}", event.kind()),
            Err(error) => {
                eprintln!("invalid event {index}: {error}");
                std::process::exit(1);
            }
        }
    }
}
