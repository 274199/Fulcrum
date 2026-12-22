//! Model transport layer: OpenAI-compatible streaming requests, SSE parsing, and response assembly.

mod chunk;
mod client;
mod error;
mod sse;
mod types;

pub use chunk::ResponseAccumulator;
pub use client::{ModelClient, ModelClientOptions, ModelStream, ModelTimeouts, RetryPolicy};
pub use error::ModelError;
pub use types::{
    ChatMessage, FunctionDefinition, ModelRequest, ModelResponse, ModelStreamEvent, ModelToolCall,
    ModelUsage, ToolCallDelta, ToolDefinition, ToolKind,
};
