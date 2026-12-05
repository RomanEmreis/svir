//! OpenAI's wire APIs: Chat Completions, which many servers speak, and the Responses API.
//!
//! Most callers never need this module: the client uses it. It is here for a custom transport or
//! a proxy that reads a stream it forwards elsewhere.

pub mod chat;
pub mod responses;
