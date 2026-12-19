//! What the scripted server does with one request.

use std::time::Duration;

use bytes::Bytes;
use hyper::header::CONTENT_TYPE;

use super::Answer;
use crate::status::{EVENT_STREAM, JSON};

/// What the scripted server does with one request: a response, played piece by piece, or no
/// response at all.
///
/// A response sends its status and headers, then its body in the pieces given, with the waits
/// between them, and then ends, or stalls: it sends nothing more and keeps the response open
/// until the client closes it.
///
/// ```
/// use std::time::Duration;
/// use svir::testing::{Answer, Reply};
///
/// // An answer whose second word comes late.
/// let slow = Reply::openai(
///     &Answer::new().text("Hello").wait(Duration::from_millis(300)).text(", world"),
/// );
///
/// // A rate limit, with the delay the server asks for.
/// let limited = Reply::status(429).header("retry-after", "2");
///
/// // An error the server explains in JSON.
/// let rejected = Reply::status(400).json(r#"{"error":{"message":"bad request"}}"#);
/// # let _ = (slow, limited, rejected);
/// ```
#[derive(Debug, Clone)]
pub struct Reply {
    pub(super) action: Action,
}

/// The kinds of reply.
#[derive(Debug, Clone)]
pub(super) enum Action {
    Respond(Response),
    Hang,
    Refuse,
}

/// A response, as it is played.
#[derive(Debug, Clone)]
pub(super) struct Response {
    pub(super) status: u16,
    pub(super) headers: Vec<(String, String)>,
    pub(super) pieces: Vec<Piece>,
    pub(super) stall: bool,
}

/// A piece of a body as it is played: bytes, or a wait before the next piece.
#[derive(Debug, Clone)]
pub(super) enum Piece {
    Bytes(Bytes),
    Wait(Duration),
}

impl Reply {
    /// Creates a response with this status, no headers, and no body: for a rejection, with
    /// [`json`](Self::json) for the server's explanation.
    ///
    /// ```
    /// use svir::testing::Reply;
    ///
    /// let unauthorized = Reply::status(401);
    /// # let _ = unauthorized;
    /// ```
    pub fn status(status: u16) -> Self {
        Self {
            action: Action::Respond(Response {
                status,
                headers: Vec::new(),
                pieces: Vec::new(),
                stall: false,
            }),
        }
    }

    /// Creates an answer stream: status 200, `content-type: text/event-stream`, and `body`, as
    /// given: for a stream an [`Answer`] cannot describe, such as a recorded one.
    ///
    /// ```
    /// use svir::testing::Reply;
    ///
    /// let reply = Reply::sse("data: [DONE]\n\n");
    /// # let _ = reply;
    /// ```
    pub fn sse(body: impl Into<Bytes>) -> Self {
        Self::status(200)
            .header(CONTENT_TYPE.as_str(), EVENT_STREAM)
            .body(body)
    }

    /// Creates the answer stream of `answer` as a Chat Completions server streams it, for
    /// [`Client::openai`](crate::Client::openai).
    pub fn openai(answer: &Answer) -> Self {
        Self::stream(answer.chat())
    }

    /// Creates the answer stream of `answer` as the Responses API streams it, for
    /// [`Client::openai_responses`](crate::Client::openai_responses).
    pub fn openai_responses(answer: &Answer) -> Self {
        Self::stream(answer.responses())
    }

    /// Creates the answer stream of `answer` as the Messages API streams it, for
    /// [`Client::anthropic`](crate::Client::anthropic).
    pub fn anthropic(answer: &Answer) -> Self {
        Self::stream(answer.messages())
    }

    /// Creates a reply that never comes: the server reads the request and never sends the
    /// headers, until the client gives up and closes the connection.
    pub fn hang() -> Self {
        Self {
            action: Action::Hang,
        }
    }

    /// Creates a reply for a request that never reaches the server.
    ///
    /// [`Scripted`](super::Scripted) fails the send as a transport error that left the request
    /// unsent, which a [`Retry`](crate::layer::Retry) may retry. [`MockServer`](super::MockServer)
    /// cannot refuse one connection of many: it closes the connection without reading the request,
    /// and the client sees a transport error that may have been sent.
    pub fn refuse() -> Self {
        Self {
            action: Action::Refuse,
        }
    }

    /// Adds a header. The name is sent lowercase. A reply that sends no response ignores it.
    ///
    /// ```
    /// use svir::testing::Reply;
    ///
    /// let limited = Reply::status(429).header("Retry-After", "2");
    /// # let _ = limited;
    /// ```
    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let Action::Respond(response) = &mut self.action {
            response
                .headers
                .push((name.to_ascii_lowercase(), value.to_owned()));
        }

        self
    }

    /// Adds a piece of the body, sent after the pieces before it. A reply that sends no response
    /// ignores it.
    ///
    /// ```
    /// use svir::testing::Reply;
    ///
    /// let reply = Reply::status(503).body("busy, ").body("try later");
    /// # let _ = reply;
    /// ```
    pub fn body(self, bytes: impl Into<Bytes>) -> Self {
        self.piece(Piece::Bytes(bytes.into()))
    }

    /// Adds `content-type: application/json` and `body`: the way a server explains an error.
    ///
    /// ```
    /// use svir::testing::Reply;
    ///
    /// let overflow = Reply::status(400)
    ///     .json(r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#);
    /// # let _ = overflow;
    /// ```
    pub fn json(self, body: impl Into<Bytes>) -> Self {
        self.header(CONTENT_TYPE.as_str(), JSON).body(body)
    }

    /// Waits this long before the next piece of the body, or before the end. A reply that sends
    /// no response ignores it.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::testing::Reply;
    ///
    /// let reply = Reply::status(500).wait(Duration::from_millis(200)).body("late");
    /// # let _ = reply;
    /// ```
    pub fn wait(self, duration: Duration) -> Self {
        self.piece(Piece::Wait(duration))
    }

    /// Sends nothing after the body, and keeps the response open until the client closes it. A
    /// reply that sends no response ignores it.
    ///
    /// ```
    /// use svir::testing::{Answer, Reply};
    ///
    /// let stalled = Reply::openai(&Answer::new().text("Hel").truncated()).stall();
    /// # let _ = stalled;
    /// ```
    pub fn stall(mut self) -> Self {
        if let Action::Respond(response) = &mut self.action {
            response.stall = true;
        }

        self
    }

    fn piece(mut self, piece: Piece) -> Self {
        if let Action::Respond(response) = &mut self.action {
            response.pieces.push(piece);
        }

        self
    }

    fn stream(pieces: Vec<Piece>) -> Self {
        let mut reply = Self::status(200).header(CONTENT_TYPE.as_str(), EVENT_STREAM);
        if let Action::Respond(response) = &mut reply.action {
            response.pieces = pieces;
        }

        reply
    }
}
