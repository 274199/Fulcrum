//! Errors returned by the model client.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("model client configuration error: {0}")]
    Configuration(String),

    #[error("authentication failed (HTTP {status}): {message}")]
    Auth { status: u16, message: String },

    #[error("rate limited (HTTP {status}): {message}")]
    RateLimit { status: u16, message: String },

    #[error("request rejected (HTTP {status}): {message}")]
    Request { status: u16, message: String },

    #[error("server error (HTTP {status}): {message}")]
    Server { status: u16, message: String },

    #[error("context length exceeded: {message}")]
    ContextLengthExceeded { message: String },

    #[error("network error: {0}")]
    Network(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("request cancelled")]
    Cancelled,
}
