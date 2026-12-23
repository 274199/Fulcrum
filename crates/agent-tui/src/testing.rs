//! Scripted host driver and protocol fixture loading for contract tests.

use crate::action::{RequestIds, UiAction};
use crate::clock::ManualClock;
use crate::model::{UiError, UiState};
use crate::reducer::apply_event;
use crate::view::render_snapshot;
use agent_protocol::{HostCommand, HostEvent};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Deserialize)]
pub struct Fixture {
    pub version: u32,
    pub name: String,
    pub description: String,
    pub commands: Vec<HostCommand>,
    pub events: Vec<HostEvent>,
}

pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("agent-protocol")
        .join("tests")
        .join("fixtures")
        .join("v1")
}

pub fn load_fixture(path: &Path) -> Result<Fixture, String> {
    let content = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    serde_json::from_str(&content).map_err(|error| format!("invalid {}: {error}", path.display()))
}

pub fn load_all_fixtures() -> Result<Vec<Fixture>, String> {
    let dir = fixture_dir();
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("failed to list {}: {error}", dir.display()))?;
    paths.retain(|path| path.extension().is_some_and(|ext| ext == "json"));
    paths.sort();
    if paths.is_empty() {
        return Err(format!("no fixtures found in {}", dir.display()));
    }
    paths.iter().map(|path| load_fixture(path)).collect()
}

#[derive(Debug, Clone)]
pub enum ScriptStep {
    Event(Box<HostEvent>),
    Action(UiAction),
    Advance(Duration),
}

impl ScriptStep {
    pub fn event(event: HostEvent) -> Self {
        Self::Event(Box::new(event))
    }
}

#[derive(Debug, Clone)]
pub struct ScriptOutcome {
    pub state: UiState,
    pub commands: Vec<HostCommand>,
    pub snapshot: String,
    pub exited: bool,
}

#[derive(Debug)]
pub struct ScriptedHarness {
    pub state: UiState,
    pub clock: ManualClock,
    pub ids: RequestIds,
    pub commands: Vec<HostCommand>,
    pub exited: bool,
}

impl ScriptedHarness {
    pub fn new() -> Self {
        Self {
            state: UiState::new(),
            clock: ManualClock::new(),
            ids: RequestIds::new(),
            commands: Vec::new(),
            exited: false,
        }
    }

    pub fn apply_event(&mut self, event: HostEvent) -> Result<(), UiError> {
        apply_event(&mut self.state, event, &self.clock)
    }

    pub fn perform(&mut self, action: UiAction) -> HostCommand {
        if let UiAction::SubmitInput { text, .. } = &action {
            self.state.record_user_message(text.clone());
        }
        let command = action.to_command(&mut self.ids);
        if matches!(action, UiAction::Shutdown) {
            self.exited = true;
        }
        self.commands.push(command.clone());
        command
    }

    pub fn run(
        mut self,
        steps: &[ScriptStep],
        width: u16,
        height: u16,
    ) -> Result<ScriptOutcome, UiError> {
        for step in steps {
            match step {
                ScriptStep::Event(event) => self.apply_event((**event).clone())?,
                ScriptStep::Action(action) => {
                    self.perform(action.clone());
                }
                ScriptStep::Advance(duration) => self.clock.advance(*duration),
            }
        }
        let snapshot = render_snapshot(&self.state, width, height);
        Ok(ScriptOutcome {
            state: self.state,
            commands: self.commands,
            snapshot,
            exited: self.exited,
        })
    }
}

impl Default for ScriptedHarness {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_script(steps: &[ScriptStep], width: u16, height: u16) -> Result<ScriptOutcome, UiError> {
    ScriptedHarness::new().run(steps, width, height)
}
