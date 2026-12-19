//! Minimal host task and bounded command/event channels (I0 skeleton).

use agent_protocol::{HostCommand, HostEvent, HostInfo};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Capacity of the bounded client -> host command channel.
pub const COMMAND_CHANNEL_CAPACITY: usize = 64;

/// Capacity of the bounded host -> client event channel.
pub const EVENT_CHANNEL_CAPACITY: usize = 1024;

#[derive(Debug, Error)]
pub enum HostError {
    #[error("host command channel is closed")]
    CommandChannelClosed,

    #[error("host task failed: {0}")]
    Task(String),
}

/// Client-side handle for one host task.
pub struct HostHandle {
    command_tx: mpsc::Sender<HostCommand>,
    event_rx: mpsc::Receiver<HostEvent>,
    task: JoinHandle<()>,
}

impl HostHandle {
    /// Sends a command to the host, waiting for bounded-channel capacity when necessary.
    pub async fn send(&self, command: HostCommand) -> Result<(), HostError> {
        self.command_tx
            .send(command)
            .await
            .map_err(|_| HostError::CommandChannelClosed)
    }

    /// Receives the next host event. Returns `None` after the host task has stopped and all
    /// pending events have been consumed.
    pub async fn recv(&mut self) -> Option<HostEvent> {
        self.event_rx.recv().await
    }

    /// Requests shutdown and waits for the host task to finish.
    pub async fn shutdown(self) -> Result<(), HostError> {
        let _ = self.command_tx.send(HostCommand::Shutdown).await;
        self.wait().await
    }

    /// Waits for the host task to finish without sending another command.
    pub async fn wait(self) -> Result<(), HostError> {
        self.task
            .await
            .map_err(|error| HostError::Task(error.to_string()))
    }
}

/// Starts the I0 host skeleton.
///
/// The host sends [`HostEvent::HostReady`] first, then waits for commands. Only `Shutdown` has
/// behavior in I0; other commands are logged by name and ignored until their owning iteration.
pub fn spawn_host(info: HostInfo) -> HostHandle {
    let (command_tx, mut command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
    let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);

    let task = tokio::spawn(async move {
        if event_tx
            .send(HostEvent::HostReady { host: info })
            .await
            .is_err()
        {
            return;
        }

        while let Some(command) = command_rx.recv().await {
            match command {
                HostCommand::Shutdown => {
                    tracing::debug!("host shutdown requested");
                    break;
                }
                other => {
                    tracing::warn!(
                        command = other.kind(),
                        "command is not implemented in the I0 host skeleton"
                    );
                }
            }
        }
    });

    HostHandle {
        command_tx,
        event_rx,
        task,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_protocol::{HostEvent, HostInfo, RequestId};

    fn test_info() -> HostInfo {
        HostInfo {
            version: "0.1.0".to_owned(),
            cwd: "C:\\work\\project".to_owned(),
            model: "test-model".to_owned(),
            context_window: 128_000,
        }
    }

    #[tokio::test]
    async fn sends_host_ready_then_stops_on_shutdown() {
        let mut host = spawn_host(test_info());

        let first = host.recv().await.expect("host should emit HostReady");
        assert_eq!(first, HostEvent::HostReady { host: test_info() });

        host.send(HostCommand::Shutdown)
            .await
            .expect("shutdown command should be accepted");
        assert!(host.wait().await.is_ok());
    }

    #[tokio::test]
    async fn unimplemented_commands_do_not_stop_the_host() {
        let mut host = spawn_host(test_info());
        assert!(matches!(
            host.recv().await,
            Some(HostEvent::HostReady { .. })
        ));

        host.send(HostCommand::Interrupt {
            request_id: RequestId::from("req-1"),
        })
        .await
        .expect("interrupt command should be accepted by the channel");
        assert!(host.send(HostCommand::Shutdown).await.is_ok());
        assert!(host.wait().await.is_ok());
    }

    #[test]
    fn channel_capacities_are_bounded() {
        assert_eq!(COMMAND_CHANNEL_CAPACITY, 64);
        assert_eq!(EVENT_CHANNEL_CAPACITY, 1024);
    }
}
