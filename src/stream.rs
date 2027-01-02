//! The answer as it arrives: its bytes, and its events.
//!
//! Both streams are state machines written by hand, so they have names and need no pinning.

use std::{
    collections::VecDeque,
    fmt,
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use futures_core::Stream;
use tokio::time::{Instant, Sleep};

use crate::{
    Completion, Error, ErrorKind, Event, LeftOut, anthropic,
    http::{Backend, Hyper},
    openai::{self, chat::truncated},
};

/// A timer. Boxed so that the streams stay `Unpin`, and `next` needs no pinning by the caller.
type Timer = Pin<Box<Sleep>>;

/// The decoder of the client's wire API: an enum, so that nothing is dispatched dynamically (D27).
#[derive(Debug)]
pub(crate) enum Decoding {
    Chat(openai::chat::Decoder),
    Responses(openai::responses::Decoder),
    Messages(anthropic::messages::Decoder),
}

impl Decoding {
    fn push(&mut self, bytes: &[u8]) -> Vec<Result<Event, Error>> {
        match self {
            Self::Chat(decoder) => decoder.push(bytes),
            Self::Responses(decoder) => decoder.push(bytes),
            Self::Messages(decoder) => decoder.push(bytes),
        }
    }

    fn finish(self) -> Result<(), Error> {
        match self {
            Self::Chat(decoder) => decoder.finish(),
            Self::Responses(decoder) => decoder.finish(),
            Self::Messages(decoder) => decoder.finish(),
        }
    }
}

/// Something that watches the items of an [`EventStream`] go by.
type Inspector = Box<dyn FnMut(&Result<Event, Error>) + Send>;

/// The bytes of a response as the server sent them, failing if it goes silent for too long.
///
/// Returned by [`Client::send`](crate::Client::send). It implements [`Stream`], and has its own
/// [`next`](Self::next). Dropping it closes the connection.
pub struct RawStream<B: Backend = Hyper> {
    body: Option<B::Body>,
    idle: Option<Idle>,
    /// The provider's ID of the response.
    request_id: Option<Box<str>>,
    left_out: LeftOut,
}

/// The idle timeout of a stream: how long silence may last, and the timer counting it.
struct Idle {
    limit: Duration,
    timer: Timer,
}

impl<B: Backend> RawStream<B> {
    pub(crate) fn new(
        body: B::Body,
        idle: Option<Duration>,
        request_id: Option<Box<str>>,
        left_out: LeftOut,
    ) -> Self {
        let mut stream = Self {
            body: Some(body),
            idle: None,
            request_id,
            left_out,
        };
        if let Some(limit) = idle {
            stream.tighten_idle(limit);
        }

        stream
    }

    /// Returns the next piece of the response as it arrived, or `None` when the response is
    /// over. A server silent past the idle timeout ends it with [`ErrorKind::Timeout`]; a
    /// broken connection with [`ErrorKind::Transport`].
    pub async fn next(&mut self) -> Option<Result<Bytes, Error>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }

    /// Returns the provider's ID of the response, from its `request-id` or `x-request-id`
    /// header, if it sent one: for a proxy to log or pass on. An error the stream ends with
    /// carries it too. See [`Error::request_id`](crate::Error::request_id).
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// Returns the optional fields the request set and the client did not send, because the
    /// model refused them.
    pub fn left_out(&self) -> LeftOut {
        self.left_out
    }

    /// `error`, naming the response it came with (D65).
    fn named(&self, error: Error) -> Error {
        error.or_request_id(self.request_id.as_deref())
    }

    /// Lowers the idle timeout to `limit`, unless it is already lower.
    fn tighten_idle(&mut self, limit: Duration) {
        if self.idle.as_ref().is_some_and(|idle| idle.limit <= limit) {
            return;
        }

        self.idle = Some(Idle {
            limit,
            timer: Box::pin(tokio::time::sleep(limit)),
        });
    }
}

impl<B: Backend> Stream for RawStream<B> {
    type Item = Result<Bytes, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        let Some(body) = this.body.as_mut() else {
            return Poll::Ready(None);
        };

        match Pin::new(body).poll_next(cx) {
            Poll::Ready(Some(Ok(bytes))) => {
                if let Some(idle) = &mut this.idle {
                    // A limit too long to be a point in time never passes: its timer stays where
                    // it is, years away.
                    if let Some(next) = Instant::now().checked_add(idle.limit) {
                        idle.timer.as_mut().reset(next);
                    }
                }
                Poll::Ready(Some(Ok(bytes)))
            }
            Poll::Ready(Some(Err(error))) => {
                this.body = None;
                Poll::Ready(Some(Err(this.named(error))))
            }
            Poll::Ready(None) => {
                this.body = None;
                Poll::Ready(None)
            }
            Poll::Pending => {
                let stalled = this
                    .idle
                    .as_mut()
                    .is_some_and(|idle| idle.timer.as_mut().poll(cx).is_ready());
                if !stalled {
                    return Poll::Pending;
                }

                this.body = None;
                Poll::Ready(Some(Err(this.named(timeout("the response stalled")))))
            }
        }
    }
}

impl<B: Backend> fmt::Debug for RawStream<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawStream").finish_non_exhaustive()
    }
}

/// The answer to one request, as a stream of events.
///
/// It implements [`Stream`], and has its own [`next`](Self::next) so that no extension trait is
/// needed to read it. [`Event::Completed`] is the last item; an error ends the stream. Dropping
/// it cancels the request. It is `Send` and owns everything it needs, so it can be moved into a
/// task.
///
/// A layer shapes the stream it passes on with [`first_token_by`](Self::first_token_by),
/// [`complete_by`](Self::complete_by), [`idle_timeout`](Self::idle_timeout), and
/// [`inspect`](Self::inspect). They leave its type as it is, so a client has the same type
/// whatever its layers.
pub struct EventStream<B: Backend = Hyper> {
    bytes: Option<RawStream<B>>,
    /// The provider's ID of the response, kept after the bytes are dropped.
    request_id: Option<Box<str>>,
    left_out: LeftOut,
    decoder: Option<Decoding>,
    queue: VecDeque<Result<Event, Error>>,
    /// Fires if nothing of the answer has arrived by then.
    first_token: Option<Timer>,
    /// Fires if the answer is not complete by then.
    complete: Option<Timer>,
    inspectors: Vec<Inspector>,
}

impl<B: Backend> EventStream<B> {
    pub(crate) fn new(bytes: RawStream<B>, decoder: Decoding) -> Self {
        Self {
            request_id: bytes.request_id.clone(),
            left_out: bytes.left_out,
            bytes: Some(bytes),
            decoder: Some(decoder),
            queue: VecDeque::new(),
            first_token: None,
            complete: None,
            inspectors: Vec::new(),
        }
    }

    /// Returns the provider's ID of the response, from its `request-id` or `x-request-id`
    /// header, if it sent one: known before the first event, for a caller that logs as the
    /// answer streams. The completion and any error the stream ends with carry it too.
    ///
    /// ```no_run
    /// use svir::prelude::*;
    ///
    /// # async fn run(client: Client, request: Request) -> Result<(), svir::Error> {
    /// let stream = client.stream(&request).await?;
    /// println!("answering as {}", stream.request_id().unwrap_or("-"));
    /// # Ok(())
    /// # }
    /// ```
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// Returns the optional fields the request set and the client did not send, because the
    /// model refused them: known before the first event. The completion carries it too.
    ///
    /// ```no_run
    /// use svir::prelude::*;
    ///
    /// # async fn run(client: Client) -> Result<(), svir::Error> {
    /// let request = Request::new("qwen3-27b").reasoning(Effort::Max).user("Plan the migration.");
    ///
    /// let stream = client.stream(&request).await?;
    /// if stream.left_out().reasoning {
    ///     println!("the model takes no such effort, and reasons as it does by default");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn left_out(&self) -> LeftOut {
        self.left_out
    }

    /// Returns the next event, or `None` when the stream is over: after
    /// [`Event::Completed`], or after an error.
    pub async fn next(&mut self) -> Option<Result<Event, Error>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }

    /// Reads the stream to its end and returns the whole answer, skipping the pieces.
    ///
    /// # Errors
    ///
    /// Fails with the error that ends the stream, such as [`ErrorKind::TruncatedStream`] for a
    /// stream that ends before the answer does.
    ///
    /// ```no_run
    /// use svir::prelude::*;
    ///
    /// # async fn run(client: Client, request: Request) -> Result<(), svir::Error> {
    /// let stream = client.stream(&request).await?;
    /// let done = stream.completion().await?;
    /// println!("{}", done.text);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn completion(mut self) -> Result<Completion, Error> {
        while let Some(event) = self.next().await {
            if let Event::Completed(done) = event? {
                return Ok(done);
            }
        }

        Err(truncated().or_request_id(self.request_id.as_deref()))
    }

    /// Fails the stream with [`ErrorKind::Timeout`] if nothing of the answer (text, reasoning, or
    /// a piece of a tool call) has arrived by `deadline`. An earlier deadline already set stays.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use svir::layer::Next;
    /// use svir::prelude::*;
    ///
    /// # #[allow(dead_code)]
    /// async fn quick(request: Request, next: Next) -> Result<EventStream, Error> {
    ///     let deadline = Instant::now() + Duration::from_secs(30);
    ///     Ok(next.run(request).await?.first_token_by(deadline))
    /// }
    /// ```
    pub fn first_token_by(mut self, deadline: std::time::Instant) -> Self {
        earlier(&mut self.first_token, deadline);
        self
    }

    /// Fails the stream with [`ErrorKind::Timeout`] if the answer is not complete by `deadline`.
    /// An earlier deadline already set stays.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use svir::layer::Next;
    /// use svir::prelude::*;
    ///
    /// # #[allow(dead_code)]
    /// async fn bounded(request: Request, next: Next) -> Result<EventStream, Error> {
    ///     let deadline = Instant::now() + Duration::from_secs(600);
    ///     Ok(next.run(request).await?.complete_by(deadline))
    /// }
    /// ```
    pub fn complete_by(mut self, deadline: std::time::Instant) -> Self {
        earlier(&mut self.complete, deadline);
        self
    }

    /// Fails the stream with [`ErrorKind::Timeout`] if the server sends nothing for `limit`. A
    /// lower limit already set, such as the client's, stays.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::layer::Next;
    /// use svir::prelude::*;
    ///
    /// # #[allow(dead_code)]
    /// async fn watchful(request: Request, next: Next) -> Result<EventStream, Error> {
    ///     Ok(next.run(request).await?.idle_timeout(Duration::from_secs(20)))
    /// }
    /// ```
    pub fn idle_timeout(mut self, limit: Duration) -> Self {
        if let Some(bytes) = self.bytes.as_mut() {
            bytes.tighten_idle(limit);
        }

        self
    }

    /// Calls `watch` with every item just before it is returned, the last one included: for
    /// metrics and logging. It sees the items; it cannot change them. A watcher added before
    /// runs first.
    ///
    /// ```
    /// use svir::layer::Next;
    /// use svir::prelude::*;
    ///
    /// # #[allow(dead_code)]
    /// async fn counted(request: Request, next: Next) -> Result<EventStream, Error> {
    ///     let stream = next.run(request).await?;
    ///     Ok(stream.inspect(|item| {
    ///         if let Ok(Event::Completed(done)) = item {
    ///             println!("{:?} tokens out", done.usage.map(|usage| usage.output));
    ///         }
    ///     }))
    /// }
    /// ```
    pub fn inspect(mut self, watch: impl FnMut(&Result<Event, Error>) + Send + 'static) -> Self {
        self.inspectors.push(Box::new(watch));
        self
    }

    /// Hands out one item, closing the stream if it is the last.
    fn deliver(&mut self, item: Result<Event, Error>) -> Poll<Option<Result<Event, Error>>> {
        // The answer, and the failure that ends it, name the response they came with. The answer
        // also says what its request went without.
        let item = match item {
            Ok(Event::Completed(mut done)) => {
                if done.request_id.is_none() {
                    done.request_id = self.request_id.as_deref().map(String::from);
                }
                done.left_out = self.left_out;
                Ok(Event::Completed(done))
            }
            Err(error) => Err(error.or_request_id(self.request_id.as_deref())),
            item => item,
        };

        if item.is_ok() {
            // Anything of the answer counts as its first token.
            self.first_token = None;
        }
        if matches!(item, Ok(Event::Completed(_)) | Err(_)) {
            // The answer is over: stop reading and close the connection.
            self.bytes = None;
            self.decoder = None;
            self.queue.clear();
            self.first_token = None;
            self.complete = None;
        }
        for watch in &mut self.inspectors {
            watch(&item);
        }

        Poll::Ready(Some(item))
    }
}

impl<B: Backend> Stream for EventStream<B> {
    type Item = Result<Event, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(item) = this.queue.pop_front() {
                return this.deliver(item);
            }
            let (Some(bytes), Some(decoder)) = (this.bytes.as_mut(), this.decoder.as_mut()) else {
                return Poll::Ready(None);
            };

            match Pin::new(bytes).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => this.queue.extend(decoder.push(&chunk)),
                Poll::Ready(Some(Err(error))) => this.queue.push_back(Err(error)),
                Poll::Ready(None) => {
                    this.bytes = None;
                    if let Some(Err(error)) = this.decoder.take().map(Decoding::finish) {
                        this.queue.push_back(Err(error));
                    }
                }
                Poll::Pending => {
                    let late = if fired(&mut this.first_token, cx) {
                        "nothing of the answer arrived in time"
                    } else if fired(&mut this.complete, cx) {
                        "the answer was not complete in time"
                    } else {
                        return Poll::Pending;
                    };

                    return this.deliver(Err(timeout(late)));
                }
            }
        }
    }
}

impl<B: Backend> fmt::Debug for EventStream<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream").finish_non_exhaustive()
    }
}

/// Sets `timer` to `deadline` unless it already fires earlier.
fn earlier(timer: &mut Option<Timer>, deadline: std::time::Instant) {
    let deadline = Instant::from_std(deadline);
    if timer.as_ref().is_some_and(|set| set.deadline() <= deadline) {
        return;
    }

    *timer = Some(Box::pin(tokio::time::sleep_until(deadline)));
}

/// Whether a timer is set and has fired. Polling it also arranges the wake-up.
fn fired(timer: &mut Option<Timer>, cx: &mut Context<'_>) -> bool {
    timer
        .as_mut()
        .is_some_and(|timer| timer.as_mut().poll(cx).is_ready())
}

fn timeout(detail: &'static str) -> Error {
    Error::new(ErrorKind::Timeout).with_detail(detail)
}
