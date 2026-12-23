//! T2 application state machine: basic prompt input, key handling and host commands.

use crate::action::{RequestIds, UiAction};
use crate::clock::Clock;
use crate::model::{UiError, UiState};
use crate::prompt::PromptBuffer;
use crate::reducer::apply_event;
use agent_protocol::{HostCommand, HostEvent, RequestId, SubmitMode};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const LEADER_TIMEOUT: Duration = Duration::from_millis(2000);

#[derive(Debug)]
pub struct TuiApp {
    pub state: UiState,
    pub prompt: PromptBuffer,
    pub ids: RequestIds,
    pending_submissions: BTreeMap<RequestId, String>,
    leader_deadline: Option<Instant>,
    pub should_quit: bool,
}

impl TuiApp {
    pub fn new() -> Self {
        Self {
            state: UiState::new(),
            prompt: PromptBuffer::new(),
            ids: RequestIds::new(),
            pending_submissions: BTreeMap::new(),
            leader_deadline: None,
            should_quit: false,
        }
    }

    pub fn prompt_text(&self) -> &str {
        self.prompt.text()
    }

    pub fn prompt_cursor(&self) -> usize {
        self.prompt.cursor()
    }

    pub fn apply_event(
        &mut self,
        event: HostEvent,
        now: Instant,
        clock: &dyn Clock,
    ) -> Result<(), UiError> {
        self.refresh_leader(now);
        match &event {
            HostEvent::InputAccepted { request_id, .. } => {
                if let Some(text) = self.pending_submissions.remove(request_id) {
                    self.state.record_user_message(text);
                }
            }
            HostEvent::SessionReset { .. } => {
                self.pending_submissions.clear();
            }
            _ => {}
        }
        apply_event(&mut self.state, event, clock)
    }

    pub fn perform_action(&mut self, action: UiAction) -> HostCommand {
        let command = action.to_command(&mut self.ids);
        if let HostCommand::SubmitInput {
            request_id, text, ..
        } = &command
        {
            self.pending_submissions
                .insert(request_id.clone(), text.clone());
        }
        if matches!(command, HostCommand::Shutdown) {
            self.should_quit = true;
        }
        command
    }

    pub fn refresh_leader(&mut self, now: Instant) -> bool {
        if let Some(deadline) = self.leader_deadline
            && now >= deadline
        {
            self.leader_deadline = None;
            return true;
        }
        false
    }

    pub fn leader_pending(&self, now: Instant) -> bool {
        self.leader_deadline.is_some_and(|deadline| now < deadline)
    }

    pub fn handle_key(&mut self, key: KeyEvent, now: Instant) -> Vec<HostCommand> {
        self.refresh_leader(now);
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if control && matches!(key.code, KeyCode::Char('c' | 'C')) {
            self.leader_deadline = None;
            if !self.prompt.is_empty() {
                self.prompt.clear();
            }
            return Vec::new();
        }

        if control && matches!(key.code, KeyCode::Char('x' | 'X')) {
            self.leader_deadline = Some(now + LEADER_TIMEOUT);
            return Vec::new();
        }

        if self.leader_deadline.is_some() {
            self.leader_deadline = None;
            return match key.code {
                KeyCode::Enter if self.state.active_turn.is_some() && !self.prompt.is_blank() => {
                    let text = self.prompt.take();
                    vec![self.perform_action(UiAction::SubmitInput {
                        text,
                        mode: SubmitMode::Queue,
                    })]
                }
                KeyCode::Char('q' | 'Q') => {
                    vec![self.perform_action(UiAction::Shutdown)]
                }
                _ => Vec::new(),
            };
        }

        match (key.code, control, alt, shift) {
            (KeyCode::Enter, false, false, false) => {
                if self.prompt.is_blank() {
                    return Vec::new();
                }
                let text = self.prompt.take();
                vec![self.perform_action(UiAction::SubmitInput {
                    text,
                    mode: SubmitMode::SendOrSteer,
                })]
            }
            (KeyCode::Esc, _, _, _) => {
                if self.state.active_turn.is_some() {
                    vec![self.perform_action(UiAction::Interrupt)]
                } else {
                    if !self.prompt.is_empty() {
                        self.prompt.clear();
                    }
                    Vec::new()
                }
            }
            (KeyCode::Char(character), false, false, _) => {
                self.prompt.insert_char(character);
                Vec::new()
            }
            (KeyCode::Backspace, _, _, _) => {
                self.prompt.backspace();
                Vec::new()
            }
            (KeyCode::Delete, _, _, _) => {
                self.prompt.delete();
                Vec::new()
            }
            (KeyCode::Left, _, _, _) => {
                self.prompt.move_left();
                Vec::new()
            }
            (KeyCode::Right, _, _, _) => {
                self.prompt.move_right();
                Vec::new()
            }
            (KeyCode::Home, _, _, _) => {
                self.prompt.move_home();
                Vec::new()
            }
            (KeyCode::End, _, _, _) => {
                self.prompt.move_end();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

impl Default for TuiApp {
    fn default() -> Self {
        Self::new()
    }
}
