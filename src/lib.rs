//! A small, composable SDK for talking to large language models.
//!
//! The core is the wire protocol between an application and a model server: the types in this
//! crate, an encoder, a decoder, a transport, and compatibility handling. Layers and tool sets
//! sit on top, opt-in. There is no agent loop: feeding tool results back is a few lines of the
//! caller's code.
//!
//! - `Client` sends a [`Request`] to an OpenAI-compatible server, to the OpenAI Responses API,
//!   or to the Anthropic Messages API, and returns the answer whole, as a [`Completion`], or as
//!   an `EventStream` of [`Event`]s.
//! - The codecs under it, [`openai::chat`], [`openai::responses`], and [`anthropic::messages`],
//!   each an encoder and a decoder, work on their own with any transport.
//! - Layers (`svir::layer`) wrap every call: retries, timeouts, tracing, or a closure.
//! - [`Toolbox`] and [`Tools`] describe tools to a model and answer its calls.
//! - `svir::testing` scripts a model server for the application's own tests.
//!
//! The [guide](https://romanemreis.github.io/svir-docs/docs/intro) covers each topic, and the
//! [examples](https://github.com/RomanEmreis/svir/tree/main/examples) show them in short
//! programs.
//!
//! ## Example
//!
//! A request is built without I/O; [`Image::path`] and [`TextFile::path`] are read only while
//! the request body streams.
//!
//! ```
//! use svir::prelude::*;
//!
//! let request = Request::new("qwen3-27b")
//!     .system("Be precise.")
//!     .reasoning(Effort::Low)
//!     .message(
//!         Message::user("What changed between these two?")
//!             .with(Image::path("before.png"))
//!             .with(Image::path("after.png"))
//!             .with(TextFile::path("diff.patch")),
//!     );
//!
//! assert_eq!(request.messages[0].parts.len(), 4);
//! ```
//!
//! ## Feature flags
//!
//! Only `client` is on by default. Without any feature, svir is the types, the codecs of all
//! three wire APIs, and the tool sets, with no I/O.
//!
//! | Feature | Enables |
//! | --- | --- |
//! | `client` | `Client`, `EventStream`, `RawStream`, the HTTP seam (`svir::http`) with its hyper backend, layers (`svir::layer`), and attachments read from disk (default) |
//! | `tls-ring` | HTTPS in the built-in transport, through rustls with the ring provider and the webpki roots; turns on `client`. It builds without a C toolchain, and has no post-quantum key exchange |
//! | `tls-aws-lc` | HTTPS in the built-in transport, through rustls with the aws-lc-rs provider and the webpki roots; turns on `client`. It prefers a post-quantum key exchange. With both TLS features on, aws-lc-rs is used |
//! | `schemars` | Schemas derived from types: `Tools::add` and `Schema::of` |
//! | `tracing` | The `Trace` layer; turns on `client` |
//! | `testing` | `svir::testing`: `MockServer`, `Scripted`, `Reply`, and `Answer`; turns on `client` |
//!
//! Plain HTTP is all a server on loopback needs. Without `tls-ring` or `tls-aws-lc`, a client
//! for an `https` URL is refused when it is built, unless it has an HTTP backend of its own,
//! which brings its TLS.

pub mod anthropic;
pub mod body;
mod decode;
mod encode;
mod error;
mod message;
mod overflow;
mod request;
mod response;
mod sse;
mod think;
mod tool;
mod tools;
mod wire;

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
mod date;
#[cfg(feature = "client")]
pub mod http;
#[cfg(feature = "client")]
pub mod layer;
pub mod openai;
#[cfg(feature = "client")]
mod status;
#[cfg(feature = "client")]
mod stream;
#[cfg(feature = "testing")]
pub mod testing;

#[cfg(feature = "client")]
pub use client::{Client, ClientBuilder, Model};
#[cfg(feature = "client")]
pub use stream::{EventStream, RawStream};

pub use decode::{Limits, Mode, Think};
pub use error::{Error, ErrorKind, Result};
pub use message::{Image, Message, Part, Role, Source, TextFile, ToolResult};
pub use request::{Cache, Effort, Request, ResponseFormat, Schema};
pub use response::{
    Completion, Event, FinishReason, LeftOut, Reasoning, ReasoningSource, Timing, ToolCallDelta,
    Usage,
};
pub use tool::{Tool, ToolCall, ToolChoice};
pub use tools::{ToolOutput, Toolbox, Tools};

/// The everyday imports: `use svir::prelude::*;` brings the client, the request and its parts,
/// the answer, tools, and errors into scope.
pub mod prelude {
    #[cfg(feature = "client")]
    pub use crate::{Client, EventStream};
    pub use crate::{
        Completion, Effort, Error, ErrorKind, Event, FinishReason, Image, Message, Part, Reasoning,
        Request, ResponseFormat, Role, Schema, TextFile, Tool, ToolCall, ToolChoice, ToolResult,
        Toolbox, Tools, Usage,
    };
}
