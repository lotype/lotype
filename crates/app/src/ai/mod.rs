//! Generic OpenAI-compatible AI provider configuration, dynamic `/models`
//! fetching, and Tokio-bridged SSE streaming implementing [`lotype_ai::LlmProvider`].

mod config;
mod models;
mod openai;

pub use config::{AiConfig, secret_account_for_workspace};
pub use models::fetch_models;
pub use openai::OpenAiProvider;
