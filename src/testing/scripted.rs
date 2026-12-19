//! The script played with no socket: a backend for the client.

use std::{
    collections::VecDeque,
    fmt,
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
    time::Duration,
};

use bytes::Bytes;
use futures_core::Stream;
use tokio::time::Sleep;

use super::{
    Received, Shared, lock,
    reply::{Action, Piece, Reply},
};
use crate::{
    Error, ErrorKind,
    http::{Backend, HttpRequest, HttpResponse, Method},
};

/// The status of a response to a request beyond the script.
pub(super) const BEYOND: u16 = 500;

/// A [`Backend`] that answers each request with the next [`Reply`] of its script, with no socket.
///
/// It is a client's HTTP backend like any other, so status mapping, timeouts, layers, and the
/// decoder all run as they do against a server. It records the requests it receives, and a
/// request beyond the script gets a response with status 500. Clones share the script and the
/// record, so a test keeps one and gives the client another.
///
/// ```
/// use svir::prelude::*;
/// use svir::testing::{Answer, Reply, Scripted};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), svir::Error> {
/// let script = Scripted::new([Reply::status(503), Reply::openai(&Answer::new().text("Hi."))]);
/// // The backend never connects: the URL only has to be one the client accepts.
/// let client = Client::openai("http://localhost").http(script.clone()).build()?;
///
/// let request = Request::new("m").user("Hello");
/// let error = client.complete(request.clone()).await.unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::Transport);
/// assert_eq!(client.complete(request).await?.text, "Hi.");
/// assert_eq!(script.requests().len(), 2);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Default)]
pub struct Scripted {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    shared: Shared,
}

impl Scripted {
    /// Creates a backend that plays `replies`, one per request, in order.
    pub fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: Arc::new(Mutex::new(replies.into_iter().collect())),
            shared: Shared::default(),
        }
    }

    /// Adds `reply` at the end of the script, for a test that decides the next reply as it
    /// goes.
    pub fn push(&self, reply: Reply) {
        lock(&self.replies).push_back(reply);
    }

    /// Returns how many replies of the script are still to be played: a refused request takes
    /// one too.
    pub fn remaining(&self) -> usize {
        lock(&self.replies).len()
    }

    /// Returns the requests received so far, in order. A refused request never arrived.
    pub fn requests(&self) -> Vec<Received> {
        self.shared.requests()
    }

    /// Returns how many responses the client closed before they were over: a stalled response,
    /// or one that never got its headers, always is.
    pub fn closed(&self) -> usize {
        self.shared.closed()
    }

    /// Waits up to `limit` for the client to close a response before it was over, and says
    /// whether it did.
    pub async fn closed_within(&self, limit: Duration) -> bool {
        self.shared.closed_within(limit).await
    }

    fn next_reply(&self) -> Option<Reply> {
        lock(&self.replies).pop_front()
    }
}

impl fmt::Debug for Scripted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scripted").finish_non_exhaustive()
    }
}

impl Backend for Scripted {
    type Body = ScriptedBody;

    async fn send(&self, request: HttpRequest) -> Result<HttpResponse<ScriptedBody>, Error> {
        let Some(reply) = self.next_reply() else {
            self.shared.received(read(request).await?);
            return Ok(HttpResponse::new(
                BEYOND,
                Vec::new(),
                ScriptedBody::new(Vec::new(), false, self.shared.clone()),
            ));
        };

        let response = match reply.action {
            Action::Refuse => {
                return Err(Error::new(ErrorKind::Transport)
                    .with_detail("the scripted server refused the connection")
                    .with_unsent());
            }
            Action::Hang => {
                self.shared.received(read(request).await?);
                // The send is dropped only when the client gives up on it.
                let _closed = Closed(self.shared.clone());
                return std::future::pending().await;
            }
            Action::Respond(response) => response,
        };

        self.shared.received(read(request).await?);
        let body = ScriptedBody::new(response.pieces, response.stall, self.shared.clone());

        Ok(HttpResponse::new(response.status, response.headers, body))
    }
}

/// Counts the client closing the exchange when dropped.
struct Closed(Shared);

impl Drop for Closed {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Reads a request whole, as a server receives it.
async fn read(request: HttpRequest) -> Result<Received, Error> {
    let mut body = Vec::new();
    if let Some(mut sent) = request.body {
        while let Some(block) = poll_fn(|cx| Pin::new(&mut sent.stream).poll_next(cx)).await {
            body.extend_from_slice(&block?);
        }
    }

    Ok(Received {
        method: method_name(request.method).to_owned(),
        path: path(&request.url).to_owned(),
        headers: request.headers,
        body: body.into(),
    })
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Post => "POST",
    }
}

/// The path of an absolute URL, with its query.
fn path(url: &str) -> &str {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);

    after_scheme.find('/').map_or("/", |at| &after_scheme[at..])
}

/// The body of a [`Scripted`] response: its pieces, with the waits between them.
///
/// Dropping it before all of it was sent, or while it stalls, counts as the client closing the
/// response.
pub struct ScriptedBody {
    pieces: std::vec::IntoIter<Piece>,
    wait: Option<Pin<Box<Sleep>>>,
    stall: bool,
    over: bool,
    shared: Shared,
}

impl ScriptedBody {
    fn new(pieces: Vec<Piece>, stall: bool, shared: Shared) -> Self {
        let over = !stall && nothing_to_send(&pieces);

        Self {
            pieces: pieces.into_iter(),
            wait: None,
            stall,
            over,
            shared,
        }
    }
}

/// Whether `pieces` hold no bytes: a response with only these left to send is over.
fn nothing_to_send(pieces: &[Piece]) -> bool {
    pieces.iter().all(|piece| matches!(piece, Piece::Wait(_)))
}

impl Stream for ScriptedBody {
    type Item = Result<Bytes, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(wait) = this.wait.as_mut() {
                ready!(wait.as_mut().poll(cx));
                this.wait = None;
            }

            match this.pieces.next() {
                Some(Piece::Bytes(bytes)) => {
                    // A response is over once all of it was sent, whether or not it is read.
                    this.over = !this.stall && nothing_to_send(this.pieces.as_slice());
                    return Poll::Ready(Some(Ok(bytes)));
                }
                Some(Piece::Wait(duration)) => {
                    this.wait = Some(Box::pin(tokio::time::sleep(duration)));
                }
                // A stalled response sends nothing more, and nothing will wake it.
                None if this.stall => return Poll::Pending,
                None => {
                    this.over = true;
                    return Poll::Ready(None);
                }
            }
        }
    }
}

impl Drop for ScriptedBody {
    fn drop(&mut self) {
        if !self.over {
            self.shared.close();
        }
    }
}

impl fmt::Debug for ScriptedBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptedBody").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::path;

    #[test]
    fn the_path_of_a_url_keeps_its_query() {
        assert_eq!(
            path("http://127.0.0.1:1/v1/models?limit=5"),
            "/v1/models?limit=5"
        );
        assert_eq!(path("https://api.example.com"), "/");
    }
}
