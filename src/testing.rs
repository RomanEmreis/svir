//! Scripted model servers, for the caller's own tests (feature `testing`).
//!
//! A test describes what the model server does with each request, as a [`Reply`], and plays the
//! script in one of two ways: [`MockServer`], an HTTP server on loopback that any client can
//! reach, or [`Scripted`], a [`Backend`](crate::http::Backend) that plays the same replies with
//! no socket at all. Both record the requests they receive, so a test can check what was sent.
//!
//! An [`Answer`] describes a common answer in neutral terms: text, reasoning, tool calls, pauses,
//! usage, and how it ends. [`Reply::openai`], [`Reply::openai_responses`], and
//! [`Reply::anthropic`] write it as the server of that wire API would, for the client of the same
//! name to read.
//!
//! ```
//! use svir::prelude::*;
//! use svir::testing::{Answer, MockServer, Reply};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let server = MockServer::start([
//!     Reply::openai(&Answer::new().tool_call("call-1", "now", "{}")),
//!     Reply::openai(&Answer::new().text("It is noon.")),
//! ])
//! .await?;
//! let client = Client::openai(server.url()).build()?;
//!
//! let first = client.complete(Request::new("m").user("What time is it?")).await?;
//! assert_eq!(first.calls[0].name, "now");
//!
//! let next = Request::new("m")
//!     .user("What time is it?")
//!     .assistant(first)
//!     .tool_result("call-1", "12:00");
//! assert_eq!(client.complete(next).await?.text, "It is noon.");
//!
//! let sent = server.requests();
//! assert_eq!(sent.len(), 2);
//! assert_eq!(sent[1].json()?["messages"][2]["role"], "tool");
//! # Ok(())
//! # }
//! ```

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use bytes::Bytes;
use serde_json::Value;
use tokio::time::Instant;

use crate::http::shown;

mod answer;
mod reply;
mod scripted;
mod server;

pub use answer::Answer;
pub use reply::Reply;
pub use scripted::{Scripted, ScriptedBody};
pub use server::MockServer;

/// How often [`closed_within`](MockServer::closed_within) looks again.
const POLL: Duration = Duration::from_millis(5);

/// A request as the scripted server received it.
///
/// `Debug` shows the names of its headers and not their values, but for `content-type` and
/// `accept`: a test may run with a real API key, and its output is kept.
#[derive(Clone)]
#[non_exhaustive]
pub struct Received {
    /// The method, such as `POST`.
    pub method: String,
    /// The path, with the query if there is one, such as `/v1/chat/completions`.
    pub path: String,
    /// Header names, lowercase, and their values, in the order they came.
    pub headers: Vec<(String, String)>,
    /// The body, whole.
    pub body: Bytes,
}

impl Received {
    /// Returns the first value of header `name`, which must be lowercase, if the request has
    /// it.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Returns the body, read as JSON: what the client sent, to check against the request.
    ///
    /// # Errors
    ///
    /// Fails for a body that is not JSON, such as the empty body of a model listing.
    pub fn json(&self) -> serde_json::Result<Value> {
        serde_json::from_slice(&self.body)
    }
}

impl fmt::Debug for Received {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Received")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("headers", &shown(&self.headers))
            .field("body", &self.body)
            .finish()
    }
}

/// Locks `mutex`. A test that panicked while holding it leaves what it guards as it was.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a scripted server has seen, shared with the test that holds it.
#[derive(Debug, Default)]
struct Record {
    requests: Vec<Received>,
    /// Responses the client closed before they were over.
    closed: usize,
}

/// A record shared between the player and the test.
#[derive(Debug, Clone, Default)]
struct Shared(Arc<Mutex<Record>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Record> {
        lock(&self.0)
    }

    fn received(&self, request: Received) {
        self.lock().requests.push(request);
    }

    fn requests(&self) -> Vec<Received> {
        self.lock().requests.clone()
    }

    fn close(&self) {
        self.lock().closed += 1;
    }

    fn closed(&self) -> usize {
        self.lock().closed
    }

    async fn closed_within(&self, limit: Duration) -> bool {
        let deadline = Instant::now().checked_add(limit);
        loop {
            if self.closed() > 0 {
                return true;
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return false;
            }

            tokio::time::sleep(POLL).await;
        }
    }
}
