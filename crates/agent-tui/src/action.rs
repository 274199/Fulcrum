//! User actions translated into host commands with deterministic request IDs.

use agent_protocol::{
    ApprovalDecision, ApprovalId, DiffRequestId, DiffScope, HostCommand, RequestId, SubmitMode,
    TurnId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    SubmitInput {
        text: String,
        mode: SubmitMode,
    },
    Interrupt,
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    Retry {
        turn_id: Option<TurnId>,
    },
    RequestDiff {
        scope: DiffScope,
        file: Option<String>,
    },
    RequestFileCompletions {
        query: String,
    },
    NewSession,
    Shutdown,
}

impl UiAction {
    pub fn to_command(&self, ids: &mut RequestIds) -> HostCommand {
        match self {
            Self::SubmitInput { text, mode } => HostCommand::SubmitInput {
                request_id: ids.next_request_id(),
                text: text.clone(),
                mode: *mode,
            },
            Self::Interrupt => HostCommand::Interrupt {
                request_id: ids.next_request_id(),
            },
            Self::ResolveApproval {
                approval_id,
                decision,
            } => HostCommand::ResolveApproval {
                approval_id: approval_id.clone(),
                decision: *decision,
            },
            Self::Retry { turn_id } => HostCommand::Retry {
                request_id: ids.next_request_id(),
                turn_id: turn_id.clone(),
            },
            Self::RequestDiff { scope, file } => HostCommand::RequestDiff {
                request_id: ids.next_diff_request_id(),
                scope: *scope,
                file: file.clone(),
            },
            Self::RequestFileCompletions { query } => HostCommand::RequestFileCompletions {
                request_id: ids.next_request_id(),
                query: query.clone(),
            },
            Self::NewSession => HostCommand::NewSession {
                request_id: ids.next_request_id(),
            },
            Self::Shutdown => HostCommand::Shutdown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestIds {
    next_request: u64,
    next_diff: u64,
}

impl RequestIds {
    pub fn new() -> Self {
        Self {
            next_request: 1,
            next_diff: 1,
        }
    }

    pub fn next_request_id(&mut self) -> RequestId {
        let id = RequestId::new(format!("tui-req-{}", self.next_request));
        self.next_request += 1;
        id
    }

    pub fn next_diff_request_id(&mut self) -> DiffRequestId {
        let id = DiffRequestId::new(format!("tui-diff-{}", self.next_diff));
        self.next_diff += 1;
        id
    }
}

impl Default for RequestIds {
    fn default() -> Self {
        Self::new()
    }
}
