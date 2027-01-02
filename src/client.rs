//! The client: one type over a wire API, a transport, and what was learned about the server.

use std::{
    borrow::Borrow,
    fmt,
    fs::File,
    future::{Future, poll_fn},
    io::Read,
    net::IpAddr,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use ::hyper::header::{
    ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName,
    HeaderValue, TRANSFER_ENCODING,
};
use bytes::Bytes;
use futures_core::Stream;
use serde::{Deserialize, Serialize};

use crate::{
    Completion, Error, ErrorKind, EventStream, LeftOut, Limits, Mode, RawStream, Request, Think,
    anthropic::messages::{
        self,
        wire::{VERSION, VERSION_HEADER},
    },
    encode,
    http::{Backend, HttpBody, HttpRequest, HttpResponse, Hyper, Method},
    layer::{Erased, Layer, Next, Wrap},
    openai::{chat, responses},
    status,
    stream::Decoding,
};

mod refused;

use refused::{Optional, Refused};

/// Connecting takes at most this long.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A response that sends nothing for this long has stalled. Generous: a local model can take
/// minutes over a long prompt before its first token.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// How long an error's body is waited for when only its message is at stake.
const MESSAGE_WAIT: Duration = Duration::from_millis(300);
/// The most of an error body that is read.
const ERROR_BODY_LIMIT: usize = 64 * 1024;
/// The most of an API key file that is read.
const KEY_FILE_LIMIT: u64 = 4096;
/// Whether the built-in transport speaks HTTPS: with the `tls-ring` or the `tls-aws-lc` feature.
const TLS: bool = cfg!(any(feature = "tls-ring", feature = "tls-aws-lc"));
/// Headers svir writes itself, or that frame the request, which a caller may not set (D38).
const RESERVED_HEADERS: [HeaderName; 8] = [
    AUTHORIZATION,
    CONTENT_TYPE,
    CONTENT_LENGTH,
    ACCEPT,
    HOST,
    TRANSFER_ENCODING,
    CONNECTION,
    HeaderName::from_static(VERSION_HEADER),
];
/// The hosted Messages API (D50).
const ANTHROPIC_URL: &str = "https://api.anthropic.com";
/// The most models one page of the Messages API's listing holds.
const MODEL_PAGE: u32 = 1000;
/// The most of a model listing that is read, all of its pages together (P23).
const LISTING_LIMIT: usize = 8 * 1024 * 1024;
/// The most pages of a model listing that are asked for (P23).
const LISTING_PAGES: usize = 100;
/// A model listing takes at most this long, all of its pages together (P23).
const LISTING_TIMEOUT: Duration = Duration::from_secs(300);

/// The wire API a client speaks (D13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    /// OpenAI-compatible Chat Completions.
    Chat,
    /// The OpenAI Responses API.
    Responses,
    /// The Anthropic Messages API.
    Messages,
}

/// A client for one model server, speaking one wire API.
///
/// Created with [`Client::openai`], [`Client::openai_responses`], or [`Client::anthropic`], and
/// [`ClientBuilder::build`]. Cheap to clone; clones share the connection pool and what was
/// learned about the server: the optional fields each of its models refuses.
///
/// `B` is the HTTP backend: the built-in [`Hyper`] unless the builder is given another. Most code
/// never names it and writes `Client`.
///
/// ```no_run
/// use svir::prelude::*;
///
/// # async fn run() -> Result<(), svir::Error> {
/// let client = Client::openai("http://127.0.0.1:1234").build()?;
/// let request = Request::new("qwen3-27b").user("Explain ownership in one paragraph.");
///
/// let mut stream = client.stream(&request).await?;
/// while let Some(event) = stream.next().await {
///     if let Event::Text(delta) = event? {
///         print!("{delta}");
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct Client<B = Hyper> {
    inner: Arc<Inner<B>>,
}

struct Inner<B> {
    http: B,
    /// Set once when the client is built, as everything here but `refused`.
    wire: Wire,
    /// Where answers are generated.
    generate_url: Box<str>,
    models_url: Box<str>,
    authorization: Option<Secret>,
    /// The caller's headers, one value per name, every value marked sensitive: `Debug` shows
    /// it as `Sensitive`.
    headers: HeaderMap,
    /// The layers, outermost first.
    layers: Box<[Box<dyn Erased<B>>]>,
    idle: Option<Duration>,
    include_usage: bool,
    /// Whether a request rejected with optional fields is retried without them (D48).
    lean_retry: bool,
    /// Whether attachments held as file paths are read (D73).
    attachment_paths: bool,
    mode: Mode,
    limits: Limits,
    think: Think,
    context: Option<u64>,
    /// The most one image counts for in admission; the encoder's default when `None`.
    image_tokens: Option<u64>,
    /// The optional fields each model refused; they are left out from then on.
    refused: Refused,
}

impl<B> Clone for Client<B> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl Client {
    /// Creates a builder for a client of an OpenAI-compatible Chat Completions server at `url`,
    /// written with or without `/v1`: LM Studio, mlx-lm, llama.cpp, vLLM, or a hosted endpoint.
    /// Finish with [`build`](ClientBuilder::build).
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234/v1").build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn openai(url: impl Into<String>) -> ClientBuilder {
        ClientBuilder::new(Wire::Chat, url.into())
    }

    /// Creates a builder for a client of the OpenAI Responses API at `url`, written with or
    /// without `/v1`: `https://api.openai.com` for the hosted API, which the built-in transport
    /// reaches with the `tls-ring` or `tls-aws-lc` feature, or a local server that serves it.
    /// Finish with [`build`](ClientBuilder::build).
    ///
    /// Nothing is stored on the server: every request carries `store: false`, and the
    /// conversation goes back whole, the encrypted reasoning of earlier answers included. Only
    /// function tools are sent.
    ///
    /// ```no_run
    /// # use svir::prelude::*;
    /// # fn build() -> Result<(), svir::Error> {
    /// let client = Client::openai_responses("https://api.openai.com")
    ///     .api_key_env("OPENAI_API_KEY")
    ///     .build()?;
    /// let local = Client::openai_responses("http://127.0.0.1:1234").build()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn openai_responses(url: impl Into<String>) -> ClientBuilder {
        ClientBuilder::new(Wire::Responses, url.into())
    }

    /// Creates a builder for a client of the Anthropic Messages API at
    /// `https://api.anthropic.com`, or elsewhere with [`base_url`](ClientBuilder::base_url).
    /// Finish with [`build`](ClientBuilder::build). The hosted API needs HTTPS: on the built-in
    /// transport, the `tls-ring` or `tls-aws-lc` feature.
    ///
    /// The Messages API needs [`Request::max_tokens`] in every request; one without it fails
    /// with [`ErrorKind::Unsupported`] before it is sent.
    ///
    /// ```no_run
    /// # use svir::prelude::*;
    /// # fn build() -> Result<(), svir::Error> {
    /// let client = Client::anthropic().api_key_env("ANTHROPIC_API_KEY").build()?;
    /// let local = Client::anthropic().base_url("http://127.0.0.1:1234").build()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn anthropic() -> ClientBuilder {
        ClientBuilder::new(Wire::Messages, ANTHROPIC_URL.to_owned())
    }
}

impl ClientBuilder {
    fn new(wire: Wire, url: String) -> Self {
        Self {
            wire,
            url,
            key: Key::None,
            headers: Vec::new(),
            allow_http: false,
            include_usage: true,
            lean_retry: true,
            attachment_paths: true,
            mode: Mode::default(),
            limits: Limits::default(),
            think: Think::default(),
            context: None,
            image_tokens: None,
            connect_timeout: CONNECT_TIMEOUT,
            idle_timeout: Some(IDLE_TIMEOUT),
            http: Http::BuiltIn(Hyper::new),
            layers: Vec::new(),
            misuse: None,
        }
    }
}

impl<B: Backend> Client<B> {
    /// Sends `request` through the client's layers and returns the answer as a stream of events,
    /// once the response has started: text, reasoning, and pieces of tool calls as they arrive,
    /// then [`Event::Completed`](crate::Event::Completed) with the whole answer.
    ///
    /// Dropping the stream cancels the request and closes the connection.
    ///
    /// # Errors
    ///
    /// Fails before the answer starts when the request cannot be sent or the server refuses it:
    /// [`ErrorKind::Transport`] for a server that cannot be reached, a kind by the status for a
    /// response that is not a success ([`ErrorKind::Authentication`] for 401,
    /// [`ErrorKind::RateLimited`] for 429, ...), [`ErrorKind::ContextOverflow`] for a request
    /// that does not fit the [`context_tokens`](ClientBuilder::context_tokens) set, and
    /// [`ErrorKind::Unsupported`] or [`ErrorKind::Attachment`] for a part that cannot be sent.
    /// A failure once the answer has started is the last item of the stream.
    ///
    /// ```no_run
    /// use svir::prelude::*;
    ///
    /// # async fn run() -> Result<(), svir::Error> {
    /// let client = Client::openai("http://127.0.0.1:1234").build()?;
    /// let request = Request::new("qwen3-27b").user("Why do rivers meander?");
    ///
    /// let mut stream = client.stream(&request).await?;
    /// while let Some(event) = stream.next().await {
    ///     match event? {
    ///         Event::Reasoning(reasoning) => eprint!("{}", reasoning.text),
    ///         Event::Text(piece) => print!("{piece}"),
    ///         Event::Completed(done) => println!("\n{:?}", done.usage),
    ///         _ => {}
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn stream(&self, request: impl Borrow<Request>) -> Result<EventStream<B>, Error> {
        if self.inner.layers.is_empty() {
            return self.direct(request.borrow()).await;
        }

        self.run_from(0, request.borrow().clone()).await
    }

    /// Runs the layers from `index` on, then the call itself.
    pub(crate) async fn run_from(
        &self,
        index: usize,
        request: Request,
    ) -> Result<EventStream<B>, Error> {
        match self.inner.layers.get(index) {
            Some(layer) => {
                let next = Next::new(self.clone(), index + 1);
                layer.call(request, next).await
            }
            None => self.direct(&request).await,
        }
    }

    /// The call itself, under every layer.
    async fn direct(&self, request: &Request) -> Result<EventStream<B>, Error> {
        let bytes = self.open(request).await?;
        let inner = &self.inner;
        let decoder = match inner.wire {
            Wire::Chat => Decoding::Chat(
                chat::Decoder::new(inner.mode)
                    .limits(inner.limits)
                    .think(inner.think),
            ),
            Wire::Responses => Decoding::Responses(
                responses::Decoder::new(inner.mode)
                    .limits(inner.limits)
                    .think(inner.think),
            ),
            Wire::Messages => Decoding::Messages(
                messages::Decoder::new(inner.mode)
                    .limits(inner.limits)
                    .think(inner.think),
            ),
        };

        Ok(EventStream::new(bytes, decoder))
    }

    /// Sends `request` through the client's layers and returns the whole answer: the
    /// [`stream`](Self::stream), read to its end.
    ///
    /// # Errors
    ///
    /// Fails as [`stream`](Self::stream) does, and with the failure that ends the stream: the
    /// server's own error inside it ([`ErrorKind::Server`]), a stream that ends before the
    /// answer does ([`ErrorKind::TruncatedStream`]), or one that breaks the protocol
    /// ([`ErrorKind::Protocol`]).
    ///
    /// ```no_run
    /// use svir::prelude::*;
    ///
    /// # async fn run() -> Result<(), svir::Error> {
    /// let client = Client::openai("http://127.0.0.1:1234").build()?;
    /// let done = client.complete(Request::new("qwen3-27b").user("Name a river.")).await?;
    ///
    /// println!("{} ({:?})", done.text, done.finish);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn complete(&self, request: impl Borrow<Request>) -> Result<Completion, Error> {
        self.stream(request).await?.completion().await
    }

    /// Sends `request` and returns the server's bytes unchanged, after status mapping and
    /// compatibility handling: for a proxy that relays the stream and reads it on the way past
    /// with the decoder of the client's wire API, such as
    /// [`openai::chat::Decoder`](crate::openai::chat::Decoder). Layers work on events, so they
    /// do not apply here.
    ///
    /// # Errors
    ///
    /// Fails as [`stream`](Self::stream) does before the answer starts, and with
    /// [`ErrorKind::Unsupported`] for a success that is not an event stream.
    ///
    /// ```no_run
    /// use svir::openai::chat::Decoder;
    /// use svir::prelude::*;
    ///
    /// # async fn run(client: Client, request: Request) -> Result<(), svir::Error> {
    /// let mut raw = client.send(&request).await?;
    /// let mut decoder = Decoder::lenient();
    /// while let Some(bytes) = raw.next().await {
    ///     let bytes = bytes?;
    ///     // Pass `bytes` on unchanged here, then read them on the way past.
    ///     for event in decoder.push(&bytes) {
    ///         if let Event::Text(piece) = event? {
    ///             print!("{piece}");
    ///         }
    ///     }
    /// }
    /// decoder.finish()?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn send(&self, request: impl Borrow<Request>) -> Result<RawStream<B>, Error> {
        self.open(request.borrow()).await
    }

    /// Lists the models the server reports, unfiltered: every page of them from the Messages
    /// API, which pages its listing, and the one page of the OpenAI APIs. The listing does not
    /// pass through layers, so it has limits of its own: 5 minutes, 100 pages, and 8 MiB, or
    /// [`Limits::wire_bytes`] when that is less, for all of it together.
    ///
    /// # Errors
    ///
    /// Fails as [`stream`](Self::stream) does for a server that cannot be reached or a status
    /// that is not a success, with [`ErrorKind::Protocol`] for a listing that is not one, with
    /// [`ErrorKind::ResponseLimit`] for one that is too long, and with [`ErrorKind::Timeout`] for
    /// one that takes too long.
    ///
    /// ```no_run
    /// use svir::Client;
    ///
    /// # async fn run() -> Result<(), svir::Error> {
    /// let client = Client::openai("http://127.0.0.1:1234").build()?;
    /// for model in client.list_models().await? {
    ///     println!("{} {}", model.id, model.name.unwrap_or_default());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn list_models(&self) -> Result<Vec<Model>, Error> {
        tokio::time::timeout(LISTING_TIMEOUT, self.listing())
            .await
            .unwrap_or_else(|_| {
                Err(Error::new(ErrorKind::Timeout)
                    .with_detail("the model listing was not complete in time"))
            })
    }

    /// Every page of the model listing. The server says when it ends, so it is held to a number
    /// of pages and of bytes: a cursor that goes round would otherwise be followed for good.
    async fn listing(&self) -> Result<Vec<Model>, Error> {
        let inner = &self.inner;
        let mut room = inner.limits.wire_bytes.min(LISTING_LIMIT);

        if inner.wire != Wire::Messages {
            return self
                .get_json(inner.models_url.to_string(), &mut room, openai_models)
                .await;
        }

        let mut models = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..LISTING_PAGES {
            let url = match &after {
                None => inner.models_url.to_string(),
                Some(id) => format!("{}&after_id={}", inner.models_url, query_value(id)),
            };
            let page = self.get_json(url, &mut room, messages_page).await?;
            models.extend(page.models);

            match page.last {
                // A page that does not move on would be asked for again and again.
                Some(last) if after.as_deref() != Some(&last) => after = Some(last),
                _ => return Ok(models),
            }
        }

        Err(too_long("the model listing has too many pages"))
    }

    /// What `read` makes of the JSON a GET of `url` answers with. `room` is how many bytes the
    /// listing may still take, less by this answer afterwards.
    async fn get_json<T>(
        &self,
        url: String,
        room: &mut usize,
        read: fn(&[u8]) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let request = self.request(Method::Get, url, None);
        let mut response = self.exchange(request).await?;

        // Every failure from here on came with the response, and names it (D65).
        self.read_listing(&mut response, room, read)
            .await
            .map_err(|error| error.or_request_id(status::request_id(&response).as_deref()))
    }

    /// What `read` makes of a response's JSON, once it is known to be a success.
    async fn read_listing<T>(
        &self,
        response: &mut HttpResponse<B::Body>,
        room: &mut usize,
        read: fn(&[u8]) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.succeeded(response).await?;

        let inner = &self.inner;
        let wait = inner.idle.unwrap_or(IDLE_TIMEOUT);
        // One byte more than there is room for tells a listing that is too long from one that
        // fits exactly.
        let body = read_some(&mut response.body, room.saturating_add(1), wait).await;
        *room = room
            .checked_sub(body.len())
            .ok_or_else(|| too_long("the model listing is longer than its limit"))?;

        read(&body)
    }

    /// Opens the answer stream, learning on the way which optional fields the model refuses.
    async fn open(&self, request: &Request) -> Result<RawStream<B>, Error> {
        let inner = &self.inner;
        if !inner.attachment_paths {
            encode::refuse_paths(request)?;
        }
        if inner.wire != Wire::Chat {
            return self.attempt(request, LeftOut::default()).await;
        }

        // In the order they are given up: a model that refuses a level is more common than a
        // server that does not report usage.
        let asks_usage = request.include_usage.unwrap_or(inner.include_usage);
        let optional = [
            request.reasoning.map(Optional::Effort),
            asks_usage.then_some(Optional::Usage),
        ];
        let mut left_out = LeftOut::default();
        for field in optional.into_iter().flatten() {
            if inner.refused.contains(&request.model, field) {
                left_out = left_out.with(field);
            }
        }

        let error = match self.attempt(request, left_out).await {
            Ok(bytes) => return Ok(bytes),
            Err(error) => error,
        };
        if !inner.lean_retry || !may_be_about_a_field(&error) {
            return Err(error);
        }

        // Nothing was generated, so trying again without a field is safe. One is given up at a
        // time, and the attempt that succeeds shows which was refused (D69). What the answer
        // must meet, the tool choice and the response format, is not optional and stays (D40).
        for field in optional.into_iter().flatten() {
            // Compared with what this request sent, not with what is known by now: a clone may
            // have learned the same meanwhile.
            let without = left_out.with(field);
            if without == left_out {
                continue;
            }

            left_out = without;
            match self.attempt(request, left_out).await {
                Ok(bytes) => {
                    inner.refused.insert(&request.model, field);
                    return Ok(bytes);
                }
                Err(later) if may_be_about_a_field(&later) => {}
                Err(_) => break,
            }
        }

        Err(error)
    }

    /// One exchange: the answer stream, or the failure, which has the response's status when the
    /// server refused the request. `left_out` is for Chat Completions only.
    async fn attempt(&self, request: &Request, left_out: LeftOut) -> Result<RawStream<B>, Error> {
        let inner = &self.inner;
        let body = match inner.wire {
            Wire::Chat => {
                let mut encoder = chat::Encoder::new()
                    .leave_out(left_out)
                    .include_usage(inner.include_usage);
                if let Some(context) = inner.context {
                    encoder = encoder.context_tokens(context);
                }
                if let Some(tokens) = inner.image_tokens {
                    encoder = encoder.image_tokens(tokens);
                }
                encoder.encode_files(request).await?
            }
            Wire::Responses => {
                let mut encoder = responses::Encoder::new();
                if let Some(context) = inner.context {
                    encoder = encoder.context_tokens(context);
                }
                if let Some(tokens) = inner.image_tokens {
                    encoder = encoder.image_tokens(tokens);
                }
                encoder.encode_files(request).await?
            }
            Wire::Messages => {
                let mut encoder = messages::Encoder::new();
                if let Some(context) = inner.context {
                    encoder = encoder.context_tokens(context);
                }
                if let Some(tokens) = inner.image_tokens {
                    encoder = encoder.image_tokens(tokens);
                }
                encoder.encode_files(request).await?
            }
        };
        let body = HttpBody {
            length: body.len(),
            stream: body.into_stream(),
        };

        let request = self.request(Method::Post, inner.generate_url.to_string(), Some(body));
        let mut response = self.exchange(request).await?;

        // Every failure from here on came with the response, and names it (D65). The stream
        // names its own.
        let id = status::request_id(&response);
        self.accept_stream(&mut response)
            .await
            .map_err(|error| error.or_request_id(id.as_deref()))?;

        Ok(RawStream::new(response.body, inner.idle, id, left_out))
    }

    /// Whether a response is the answer stream: a success, and an event stream.
    async fn accept_stream(&self, response: &mut HttpResponse<B::Body>) -> Result<(), Error> {
        self.succeeded(response).await?;
        if !status::is_event_stream(response.header(CONTENT_TYPE.as_str())) {
            return Err(Error::new(ErrorKind::Unsupported)
                .with_detail("the response is not an event stream"));
        }

        Ok(())
    }

    fn request(&self, method: Method, url: String, body: Option<HttpBody>) -> HttpRequest {
        let mut headers = Vec::new();
        if body.is_some() {
            headers.push((CONTENT_TYPE.as_str().to_owned(), status::JSON.to_owned()));
            headers.push((ACCEPT.as_str().to_owned(), status::EVENT_STREAM.to_owned()));
        }
        if self.inner.wire == Wire::Messages {
            headers.push((VERSION_HEADER.to_owned(), VERSION.to_owned()));
        }
        if let Some(key) = &self.inner.authorization {
            headers.push((
                AUTHORIZATION.as_str().to_owned(),
                format!("Bearer {}", key.0),
            ));
        }
        // Validated as ASCII when the client was built, so nothing is lost on the way to text.
        headers.extend(self.inner.headers.iter().map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        }));

        HttpRequest {
            method,
            url,
            headers,
            body,
        }
    }

    /// Sends a request and waits for the response headers, no longer than the idle timeout.
    async fn exchange(&self, request: HttpRequest) -> Result<HttpResponse<B::Body>, Error> {
        let sent = self.inner.http.send(request);
        match self.inner.idle {
            None => sent.await,
            Some(idle) => tokio::time::timeout(idle, sent).await.map_err(|_| {
                Error::new(ErrorKind::Timeout).with_detail("the server sent no response")
            })?,
        }
    }

    /// Whether a response is a success; if not, the error it stands for, read from as much of its
    /// body as is worth waiting for.
    async fn succeeded(&self, response: &mut HttpResponse<B::Body>) -> Result<(), Error> {
        if (200..300).contains(&response.status) {
            return Ok(());
        }

        let wait = if status::kind_is_in_body(response.status) {
            self.inner.idle.unwrap_or(IDLE_TIMEOUT)
        } else {
            MESSAGE_WAIT
        };
        let body = read_some(&mut response.body, ERROR_BODY_LIMIT, wait).await;
        let mut error = status::classify(
            response.status,
            status::retry_after(response),
            &body,
            self.secrets(),
        );

        // The server's verdict on retrying stands over the status's (D64).
        if let Some(retryable) = status::should_retry(response) {
            error = error.with_retryable(retryable);
        }
        Err(error)
    }

    /// The credentials a request carries: the API key, and the values of the caller's headers,
    /// any of which may be one.
    fn secrets(&self) -> impl Iterator<Item = &str> {
        let key = self.inner.authorization.iter().map(|key| &*key.0);
        let headers = self.inner.headers.values();

        key.chain(headers.filter_map(|value| value.to_str().ok()))
    }
}

impl<B> fmt::Debug for Client<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("url", &self.inner.generate_url)
            .field("api_key", &self.inner.authorization)
            .field("headers", &self.inner.headers)
            .field("mode", &self.inner.mode)
            .finish_non_exhaustive()
    }
}

/// Whether a rejection may be about an optional field: a 400 or 422 the body does not explain
/// otherwise, as a context overflow or a blocked prompt (D26, D36).
fn may_be_about_a_field(error: &Error) -> bool {
    matches!(error.status(), Some(400 | 422)) && error.kind() == ErrorKind::Unsupported
}

/// A builder for a [`Client`], created by [`Client::openai`], [`Client::openai_responses`], or
/// [`Client::anthropic`].
///
/// Every setting has a default; [`build`](Self::build) validates them and makes the client.
///
/// ```
/// use std::time::Duration;
/// use svir::Client;
///
/// let client = Client::openai("http://127.0.0.1:1234")
///     .api_key("lm-studio")
///     .context_tokens(32_768)
///     .idle_timeout(Duration::from_secs(60))
///     .build()?;
/// # Ok::<(), svir::Error>(())
/// ```
#[must_use = "a builder does nothing until `build` is called"]
pub struct ClientBuilder<B = Hyper> {
    wire: Wire,
    url: String,
    key: Key,
    /// As given; validated by `build`.
    headers: Vec<(String, String)>,
    allow_http: bool,
    include_usage: bool,
    lean_retry: bool,
    attachment_paths: bool,
    mode: Mode,
    limits: Limits,
    think: Think,
    context: Option<u64>,
    image_tokens: Option<u64>,
    connect_timeout: Duration,
    idle_timeout: Option<Duration>,
    http: Http<B>,
    layers: Vec<Box<dyn Erased<B>>>,
    /// A mistake in how the builder was used, reported by `build`.
    misuse: Option<&'static str>,
}

/// Where the backend comes from: built when the client is, or given by the caller.
enum Http<B> {
    BuiltIn(fn(Duration) -> Result<B, Error>),
    Given(B),
}

enum Key {
    None,
    Value(String),
    Env(String),
    File(PathBuf),
}

impl<B> ClientBuilder<B> {
    /// Sets the API key, sent as a Bearer token in `authorization` with every request. No key
    /// is sent by default.
    ///
    /// Surrounding whitespace is dropped. The key is never shown: not in `Debug`, errors, or
    /// events. A key that is empty, or holds whitespace or a control character inside, is
    /// [`ErrorKind::Config`] when the client is built.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").api_key("lm-studio").build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.key = Key::Value(key.into());
        self
    }

    /// Reads the API key from the environment variable `name` when the client is built, and
    /// sends it as [`api_key`](Self::api_key) does. svir reads no variable unless told to.
    ///
    /// A variable that is not set, or not text, is [`ErrorKind::Config`] when the client is
    /// built. The error never has the variable's value, and has its name only when that is
    /// written as such names are, in capitals, digits, and underscores: anything else may be a
    /// key passed here by mistake.
    ///
    /// ```no_run
    /// use svir::Client;
    ///
    /// let client = Client::openai("https://api.openai.com")
    ///     .api_key_env("OPENAI_API_KEY")
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn api_key_env(mut self, name: impl Into<String>) -> Self {
        self.key = Key::Env(name.into());
        self
    }

    /// Reads the API key from the file at `path` when the client is built, and sends it as
    /// [`api_key`](Self::api_key) does: for a key mounted as a secret. The file holds the key
    /// and nothing else; surrounding whitespace is dropped.
    ///
    /// A file that cannot be read, or holds more than 4 KiB, is [`ErrorKind::Config`] when the
    /// client is built.
    ///
    /// ```no_run
    /// use svir::Client;
    ///
    /// let client = Client::anthropic()
    ///     .api_key_file("/run/secrets/anthropic-key")
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn api_key_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.key = Key::File(path.into());
        self
    }

    /// Sends header `name` with every request, the model listing too: for a gateway or a hosted
    /// endpoint that asks for attribution, an organization or a project, or a key of its own.
    /// Setting a name again replaces the earlier value; names are not case-sensitive.
    ///
    /// The value may be a credential, so it is withheld wherever the client or its requests are
    /// shown. These are [`ErrorKind::Config`] when the client is built:
    ///
    /// - a name that is not a valid header name;
    /// - a value with a line break or another control character, or text that is not ASCII;
    /// - a header svir writes itself, or that frames the request: `authorization`,
    ///   `content-type`, `content-length`, `accept`, `host`, `transfer-encoding`, `connection`,
    ///   and `anthropic-version`.
    ///
    /// The API key goes through [`api_key`](Self::api_key).
    ///
    /// ```no_run
    /// # use svir::prelude::*;
    /// # fn build() -> Result<(), svir::Error> {
    /// let client = Client::openai("https://gateway.example.com/v1")
    ///     .api_key_env("GATEWAY_KEY")
    ///     .header("x-title", "My App")
    ///     .build()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Sets where the server is, with or without `/v1`, in place of the URL the builder was
    /// created with: for the Messages API, a server other than the hosted one, such as a local
    /// server with a Messages endpoint.
    ///
    /// A URL with credentials, a query, or a fragment is [`ErrorKind::Config`] when the client
    /// is built, and so is one that is not `http` or `https`.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let local = Client::anthropic().base_url("http://127.0.0.1:1234").build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    /// Allows plain HTTP to a host that is not loopback, for a model server on a trusted network.
    ///
    /// Without it, plain HTTP goes only to loopback, `localhost` or an address such as
    /// `127.0.0.1` or `[::1]`, and an `http` URL to any other host is [`ErrorKind::Config`] when
    /// the client is built.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://192.168.1.50:8080").allow_http().build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn allow_http(mut self) -> Self {
        self.allow_http = true;
        self
    }

    /// Sets whether to ask a Chat Completions server for token usage, with
    /// `stream_options.include_usage`, when a request does not say. On by default; a refusal of
    /// the field is found out once per model and remembered, unless
    /// [`lean_retry`](Self::lean_retry) is off. The Messages and Responses APIs report usage
    /// unasked.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").include_usage(false).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn include_usage(mut self, include: bool) -> Self {
        self.include_usage = include;
        self
    }

    /// Sets whether a 400 or 422 from a Chat Completions server, to a request with optional
    /// fields, is retried without them. On by default.
    ///
    /// The effort is left out first, then the asking for usage too, so a rejected request is sent
    /// at most three times. What an answer shows to be refused, this level of effort or
    /// `stream_options`, is left out of later requests to the same model, for as long as the
    /// client or a clone of it lives. [`Completion::left_out`] says what an answer went without.
    /// What the answer must meet, the tool choice and the response format, is never left out,
    /// and a rejection that says the request does not fit or was filtered is not retried.
    ///
    /// Turned off, the rejection is the call's error, [`ErrorKind::Unsupported`] with the
    /// server's message, and the next request carries the fields again: for a caller that
    /// keeps the settings it asked with, or counts its own attempts. The Messages and Responses
    /// APIs have no such retry: their requests carry only what was set.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").lean_retry(false).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn lean_retry(mut self, retry: bool) -> Self {
        self.lean_retry = retry;
        self
    }

    /// Sets whether the client reads attachments held as file paths: on by default.
    ///
    /// Turn it off for a client whose messages come from elsewhere, such as JSON a browser sent,
    /// read into a [`Message`](crate::Message) or a [`Request`]. An attachment there can name any
    /// file the application can read, and its content would go to the model. With `false`, a
    /// request with such an attachment fails with [`ErrorKind::Attachment`] before any file is
    /// opened; attachments held in memory are sent as before.
    ///
    /// ```no_run
    /// use svir::{Client, ErrorKind, Message, Request};
    ///
    /// # async fn run(from_browser: &str) -> Result<(), Box<dyn std::error::Error>> {
    /// let client = Client::openai("http://127.0.0.1:1234").attachment_paths(false).build()?;
    ///
    /// // {"role":"user","parts":[{"file":{"name":"notes","path":"/etc/passwd"}}]}
    /// let message: Message = serde_json::from_str(from_browser)?;
    /// let error = client.complete(Request::new("m").message(message)).await.unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::Attachment);
    /// # Ok(())
    /// # }
    /// ```
    pub fn attachment_paths(mut self, read: bool) -> Self {
        self.attachment_paths = read;
        self
    }

    /// Sets how strictly responses are read: [`Mode::Strict`] by default, where anything
    /// unknown or inconsistent is an error.
    ///
    /// ```
    /// use svir::{Client, Mode};
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").mode(Mode::Lenient).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// Reads responses leniently, as [`Mode::Lenient`]: unknown input is skipped and
    /// inconsistent metadata tolerated. Limits, truncation, and the consistency of tool calls
    /// hold all the same.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").lenient().build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn lenient(self) -> Self {
        self.mode(Mode::Lenient)
    }

    /// Sets the bounds on one response: its bytes, the bytes of one event, and its tool calls.
    /// Reaching one fails the response with [`ErrorKind::ResponseLimit`]. The defaults are
    /// those of [`Limits::default`].
    ///
    /// ```
    /// use svir::{Client, Limits};
    ///
    /// let client = Client::openai("http://127.0.0.1:1234")
    ///     .limits(Limits::default().tool_calls(8))
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Sets what to do with `<think>` tags in the answer text: [`Think::Split`] by default, which
    /// reads them as reasoning.
    ///
    /// ```
    /// use svir::{Client, Think};
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").think(Think::Keep).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn think(mut self, think: Think) -> Self {
        self.think = think;
        self
    }

    /// Sets the model's context size, so a request that cannot fit fails before it is sent,
    /// with [`ErrorKind::ContextOverflow`]. Unset by default: every request is sent.
    ///
    /// The request is measured by its body length in bytes, which never underestimates text,
    /// with each image counted as no more than [`image_tokens`](Self::image_tokens). The
    /// measure plus [`Request::max_tokens`] must fit, and `max_tokens` must not be 0.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").context_tokens(32_768).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn context_tokens(mut self, tokens: u64) -> Self {
        self.context = Some(tokens);
        self
    }

    /// Sets the most one image counts for when a request is measured against
    /// [`context_tokens`](Self::context_tokens): its base64 length, but no more than this many
    /// tokens. 16384 by default, the most the common vision encoders make of one image at their
    /// default settings; hosted APIs charge far less. Without `context_tokens` it has no effect.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::anthropic()
    ///     .base_url("http://127.0.0.1:1234")
    ///     .context_tokens(200_000)
    ///     .image_tokens(1_600)
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn image_tokens(mut self, tokens: u64) -> Self {
        self.image_tokens = Some(tokens);
        self
    }

    /// Sets how long opening a connection to the server may take, from finding its address to the
    /// end of the TLS handshake: 10 seconds by default. A connection that takes longer fails with
    /// [`ErrorKind::Timeout`], and the request never reached the server. A backend given with
    /// [`http`](Self::http) keeps its own.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234")
    ///     .connect_timeout(Duration::from_secs(3))
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets how long the server may send nothing, before the response and between its pieces:
    /// 5 minutes by default, which a local model may need over a long prompt before its first
    /// token. A server silent for longer fails the call with [`ErrorKind::Timeout`].
    ///
    /// Limits on the time to the first token or to the whole answer are layers:
    /// [`Timeout`](crate::layer::Timeout).
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234")
    ///     .idle_timeout(Duration::from_secs(30))
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = Some(timeout);
        self
    }

    /// Waits for the server as long as it takes: no idle timeout, before the response or
    /// during it.
    ///
    /// ```
    /// use svir::Client;
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").no_idle_timeout().build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn no_idle_timeout(mut self) -> Self {
        self.idle_timeout = None;
        self
    }

    /// Uses `backend` for HTTP instead of the built-in one: for a proxy, client certificates, or
    /// other roots. [`connect_timeout`](Self::connect_timeout) then does not apply.
    ///
    /// The backend brings its own TLS, so an `https` URL needs neither `tls-ring` nor
    /// `tls-aws-lc`. The rest of the URL is checked as for the built-in one: plain HTTP to a host
    /// that is not loopback still needs [`allow_http`](Self::allow_http).
    ///
    /// Call it before adding layers: a layer is tied to the backend it was added for, so a
    /// builder that had layers before is [`ErrorKind::Config`] when the client is built.
    ///
    /// ```
    /// use svir::http::{Backend, BoxBody, HttpRequest, HttpResponse};
    /// use svir::{Client, Error};
    ///
    /// struct Mine;
    ///
    /// impl Backend for Mine {
    ///     type Body = BoxBody;
    ///
    ///     async fn send(&self, request: HttpRequest) -> Result<HttpResponse<BoxBody>, Error> {
    ///         // Send `request` through a proxy, with client certificates, or other roots.
    ///         # let _ = request;
    ///         # unimplemented!()
    ///     }
    /// }
    ///
    /// let client = Client::openai("http://127.0.0.1:1234").http(Mine).build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn http<C: Backend>(self, backend: C) -> ClientBuilder<C> {
        let misuse = if self.layers.is_empty() {
            self.misuse
        } else {
            Some("http() must be called before layers are added")
        };

        ClientBuilder {
            wire: self.wire,
            url: self.url,
            key: self.key,
            headers: self.headers,
            allow_http: self.allow_http,
            include_usage: self.include_usage,
            lean_retry: self.lean_retry,
            attachment_paths: self.attachment_paths,
            mode: self.mode,
            limits: self.limits,
            think: self.think,
            context: self.context,
            image_tokens: self.image_tokens,
            connect_timeout: self.connect_timeout,
            idle_timeout: self.idle_timeout,
            http: Http::Given(backend),
            layers: Vec::new(),
            misuse,
        }
    }

    /// Validates the configuration and builds the client. Nothing is sent yet: the first
    /// connection is made by the first request.
    ///
    /// # Errors
    ///
    /// Fails with [`ErrorKind::Config`] for a URL that is not acceptable (one with credentials,
    /// a query, or a fragment; plain HTTP to a host that is not loopback without
    /// [`allow_http`](Self::allow_http); `https` on the built-in transport without the
    /// `tls-ring` or `tls-aws-lc` feature), an API key that cannot be read, a header that cannot
    /// be sent, or
    /// [`http`](Self::http) called after layers were added.
    ///
    /// ```
    /// use svir::{Client, ErrorKind};
    ///
    /// let error = Client::openai("http://example.com").build().unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::Config);
    /// ```
    pub fn build(self) -> Result<Client<B>, Error> {
        if let Some(misuse) = self.misuse {
            return Err(config(misuse));
        }

        // Only the built-in transport depends on a TLS feature: a backend of the caller's own
        // brings its transport, and an https URL is for it to serve.
        let https = TLS || matches!(self.http, Http::Given(_));
        let base = base_url(&self.url, self.allow_http, https)?;
        let authorization = self.key.resolve()?;
        let headers = headers(self.headers)?;
        let http = match self.http {
            Http::Given(backend) => backend,
            Http::BuiltIn(make) => make(self.connect_timeout)?,
        };
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                wire: self.wire,
                generate_url: match self.wire {
                    Wire::Chat => format!("{base}/v1/chat/completions"),
                    Wire::Responses => format!("{base}/v1/responses"),
                    Wire::Messages => format!("{base}/v1/messages"),
                }
                .into_boxed_str(),
                models_url: match self.wire {
                    Wire::Chat | Wire::Responses => format!("{base}/v1/models"),
                    Wire::Messages => format!("{base}/v1/models?limit={MODEL_PAGE}"),
                }
                .into_boxed_str(),
                authorization,
                headers,
                layers: self.layers.into_boxed_slice(),
                idle: self.idle_timeout,
                include_usage: self.include_usage,
                lean_retry: self.lean_retry,
                attachment_paths: self.attachment_paths,
                mode: self.mode,
                limits: self.limits,
                think: self.think,
                context: self.context,
                image_tokens: self.image_tokens,
                refused: Refused::default(),
            }),
        })
    }
}

impl<B: Backend> ClientBuilder<B> {
    /// Adds a layer around every call made with [`stream`](Client::stream) or
    /// [`complete`](Client::complete). The first layer added is the outermost: it sees the
    /// request first and the answer last.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::Client;
    /// use svir::layer::{Retry, Timeout};
    ///
    /// let client = Client::openai("http://127.0.0.1:1234")
    ///     .layer(Retry::connect(3))
    ///     .layer(Timeout::first_token(Duration::from_secs(120)))
    ///     .build()?;
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn layer(mut self, layer: impl Layer<B>) -> Self {
        self.layers.push(Box::new(layer));
        self
    }

    /// Adds a closure as a layer, as [`layer`](Self::layer) does. It gets the request and the
    /// rest of the stack, and returns the answer:
    ///
    /// ```no_run
    /// # use svir::prelude::*;
    /// # fn build() -> Result<(), svir::Error> {
    /// let client = Client::openai("http://127.0.0.1:1234")
    ///     .wrap(|request, next| async move {
    ///         let started = std::time::Instant::now();
    ///         let answer = next.run(request).await;
    ///         println!("the response started after {:?}", started.elapsed());
    ///         answer
    ///     })
    ///     .build()?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// `next.run` resolves when the response starts, not when the answer is complete; to see the
    /// whole answer, use [`EventStream::inspect`] on what it returns.
    pub fn wrap<F, Fut>(self, layer: F) -> Self
    where
        F: Fn(Request, Next<B>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<EventStream<B>, Error>> + Send + 'static,
    {
        self.layer(Wrap(layer))
    }
}

impl<B> fmt::Debug for ClientBuilder<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not validated yet: what `build` refuses in a URL is where a credential would be.
        let url = if self.url.contains(['@', '?', '#']) {
            crate::http::WITHHELD
        } else {
            &self.url
        };

        f.debug_struct("ClientBuilder")
            .field("url", &url)
            .finish_non_exhaustive()
    }
}

impl Key {
    fn resolve(self) -> Result<Option<Secret>, Error> {
        let key = match self {
            Key::None => return Ok(None),
            Key::Value(key) => key,
            Key::Env(name) => std::env::var(&name).map_err(|_| {
                if is_variable_name(&name) {
                    config(format!(
                        "the API key variable {name} is not set or not text"
                    ))
                } else {
                    config(
                        "the API key variable is not set or not text; api_key_env takes the name \
                         of a variable, not a key",
                    )
                }
            })?,
            Key::File(path) => {
                let unreadable = |source: std::io::Error| {
                    config("the API key file cannot be read").with_source(source)
                };

                // By what is read, not by the size of the file, which a pipe or a device has not.
                let mut key = Vec::new();
                File::open(&path)
                    .and_then(|file| file.take(KEY_FILE_LIMIT + 1).read_to_end(&mut key))
                    .map_err(unreadable)?;
                if key.len() as u64 > KEY_FILE_LIMIT {
                    return Err(config("the API key file is too large to be a key"));
                }

                // The error of a failed conversion holds the bytes: it is not passed on (D19).
                String::from_utf8(key).map_err(|_| config("the API key file is not text"))?
            }
        };
        let key = key.trim();
        if key.is_empty() || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(config("the API key is empty or is not a single token"));
        }
        Ok(Some(Secret(key.into())))
    }
}

/// Whether `name` is written as the name of an environment variable usually is, and so is no key.
fn is_variable_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Validates the caller's headers. A name given again replaces the earlier value, and every value
/// is marked sensitive. An error names the header, never its value.
fn headers(given: Vec<(String, String)>) -> Result<HeaderMap, Error> {
    let mut headers = HeaderMap::with_capacity(given.len());
    for (name, value) in given {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| config("a header name is not valid"))?;
        if RESERVED_HEADERS.contains(&name) {
            return Err(config(format!(
                "the header {name} is set by svir, not by the caller"
            )));
        }
        // `HeaderValue` also takes bytes above ASCII, which it cannot give back as text, and the
        // HTTP seam carries text; what a server makes of them varies anyway.
        let mut value = HeaderValue::from_str(&value)
            .ok()
            .filter(|value| value.to_str().is_ok())
            .ok_or_else(|| {
                config(format!(
                    "the value of header {name} is not valid: it holds a line break, another \
                     control character, or text that is not ASCII"
                ))
            })?;
        value.set_sensitive(true);

        headers.insert(name, value);
    }

    Ok(headers)
}

/// An API key. Never shown.
#[derive(Clone)]
struct Secret(Box<str>);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(crate::http::WITHHELD)
    }
}

/// A model, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Model {
    /// The ID to put in a request.
    pub id: String,
    /// A display name, when the server gives one.
    #[serde(default)]
    pub name: Option<String>,
}

fn malformed() -> Error {
    Error::new(ErrorKind::Protocol).with_detail("the model listing is malformed")
}

fn too_long(detail: &'static str) -> Error {
    Error::new(ErrorKind::ResponseLimit).with_detail(detail)
}

/// A listing as an OpenAI API sends it: one page with every model. Read into these types and not
/// into a JSON value, which takes up to a hundred times the memory of its text.
#[derive(Deserialize)]
struct OpenAiListing {
    data: Vec<Model>,
}

/// One page of a listing as the Messages API sends it.
#[derive(Deserialize)]
struct MessagesListing {
    data: Vec<MessagesModel>,
    has_more: Option<bool>,
    last_id: Option<String>,
}

#[derive(Deserialize)]
struct MessagesModel {
    id: String,
    display_name: Option<String>,
}

/// The models of a listing from an OpenAI API.
fn openai_models(listing: &[u8]) -> Result<Vec<Model>, Error> {
    let listing: OpenAiListing = serde_json::from_slice(listing).map_err(|_| malformed())?;

    Ok(listing.data)
}

/// One page of the Messages API's listing.
struct Page {
    models: Vec<Model>,
    /// The last model's ID, when more follow it.
    last: Option<String>,
}

/// One page of the Messages API's listing, which pages it.
fn messages_page(page: &[u8]) -> Result<Page, Error> {
    let page: MessagesListing = serde_json::from_slice(page).map_err(|_| malformed())?;
    let models = page
        .data
        .into_iter()
        .map(|model| Model {
            id: model.id,
            name: model.display_name,
        })
        .collect();

    // A page with more after it says where they start.
    let last = match page.last_id {
        Some(last) if page.has_more == Some(true) => Some(last),
        None if page.has_more == Some(true) => return Err(malformed()),
        _ => None,
    };

    Ok(Page { models, last })
}

/// `value` as it may stand in a query: unreserved characters as they are, every other byte
/// percent-encoded.
fn query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Reads up to `limit` bytes of a body for at most `wait`, keeping what arrived.
async fn read_some<S>(body: &mut S, limit: usize, wait: Duration) -> Vec<u8>
where
    S: Stream<Item = Result<Bytes, Error>> + Unpin,
{
    let mut out = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        while out.len() < limit {
            let Some(Ok(chunk)) = poll_fn(|cx| Pin::new(&mut *body).poll_next(cx)).await else {
                break;
            };
            let room = limit - out.len();
            out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
    })
    .await;
    out
}

fn config(detail: impl Into<std::borrow::Cow<'static, str>>) -> Error {
    Error::new(ErrorKind::Config).with_detail(detail)
}

/// Validates a base URL and returns it without a trailing slash or `/v1`. `https` says whether
/// the transport speaks HTTPS.
fn base_url(url: &str, allow_http: bool, https: bool) -> Result<String, Error> {
    let url = url.trim();
    if url.contains('#') {
        return Err(config("the base URL has a fragment"));
    }
    let uri: ::hyper::Uri = url
        .parse()
        .map_err(|_| config("the base URL is not a valid URL"))?;
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return Err(config("the base URL needs a scheme and a host"));
    };
    if authority.as_str().contains('@') {
        return Err(config("the base URL has credentials"));
    }
    if uri.query().is_some() {
        return Err(config("the base URL has a query"));
    }

    // hyper takes a port it cannot read for none, and connects to the default one of the scheme.
    let port = authority.as_str().strip_prefix(authority.host());
    if !matches!(port, Some("" | ":")) && authority.port_u16().is_none() {
        return Err(config("the port of the base URL is not valid"));
    }

    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return Err(config("the base URL is not http or https")),
    };
    if secure && !https {
        return Err(config(
            "an https URL needs the `tls-ring` or the `tls-aws-lc` feature",
        ));
    }
    if !secure && !allow_http && !is_loopback(authority.host()) {
        return Err(config(
            "plain HTTP to a host that is not loopback; use https, or allow_http()",
        ));
    }

    let path = uri.path().trim_end_matches('/');
    let path = path.strip_suffix("/v1").unwrap_or(path);
    Ok(format!("{scheme}://{authority}{path}"))
}

fn is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_base_url_is_normalized() {
        for url in [
            "http://127.0.0.1:1234",
            "http://127.0.0.1:1234/",
            "http://127.0.0.1:1234/v1",
            " http://127.0.0.1:1234/v1/ ",
        ] {
            assert_eq!(
                base_url(url, false, true).unwrap(),
                "http://127.0.0.1:1234",
                "{url}"
            );
        }
        assert_eq!(
            base_url("http://localhost:8080/openai/v1", false, true).unwrap(),
            "http://localhost:8080/openai"
        );
    }

    #[test]
    fn the_messages_api_is_hosted_unless_told_otherwise() {
        let hosted = Client::anthropic().build();
        if cfg!(any(feature = "tls-ring", feature = "tls-aws-lc")) {
            let client = hosted.unwrap();
            assert_eq!(
                &*client.inner.generate_url,
                "https://api.anthropic.com/v1/messages"
            );
            assert_eq!(
                &*client.inner.models_url,
                "https://api.anthropic.com/v1/models?limit=1000"
            );
        } else {
            assert_eq!(hosted.unwrap_err().kind(), ErrorKind::Config);
        }

        let local = Client::anthropic()
            .base_url("http://127.0.0.1:1234/v1")
            .build()
            .unwrap();
        assert_eq!(
            &*local.inner.generate_url,
            "http://127.0.0.1:1234/v1/messages"
        );
    }

    #[test]
    fn a_model_id_is_escaped_in_the_query() {
        assert_eq!(query_value("claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(query_value("a b&c"), "a%20b%26c");
    }

    #[test]
    fn an_https_url_needs_a_transport_that_speaks_https() {
        assert_eq!(
            base_url("https://api.example.com/v1", false, true).unwrap(),
            "https://api.example.com"
        );

        let error = base_url("https://api.example.com/v1", false, false).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Config);
        assert_eq!(
            error.detail(),
            Some("an https URL needs the `tls-ring` or the `tls-aws-lc` feature")
        );
    }

    #[test]
    fn unsafe_base_urls_are_refused() {
        for url in [
            "http://user:pass@127.0.0.1:1234/v1",
            "http://127.0.0.1:1234/v1?key=x",
            "http://127.0.0.1:1234/v1#x",
            "http://example.com/v1",
            "ftp://127.0.0.1/v1",
            "http://127.0.0.1:99999",
            "http://[::1]:65536/v1",
            "127.0.0.1:1234",
        ] {
            let error = base_url(url, false, true).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Config, "{url}");
        }
        assert!(base_url("http://192.168.1.50:8080/v1", true, true).is_ok());
        assert!(base_url("http://[::1]:1234/v1", false, true).is_ok());
    }

    #[test]
    fn an_api_key_is_one_token_and_never_shown() {
        let key = Key::Value(" secret-key\n".into())
            .resolve()
            .unwrap()
            .unwrap();
        assert_eq!(&*key.0, "secret-key");
        assert_eq!(format!("{key:?}"), "<withheld>");
        assert!(Key::Value("two words".into()).resolve().is_err());
        assert!(Key::Value("  ".into()).resolve().is_err());
        assert!(
            Key::Env("SVIR_TEST_KEY_THAT_IS_NOT_SET".into())
                .resolve()
                .is_err()
        );
        assert!(Key::None.resolve().unwrap().is_none());
    }

    #[test]
    fn a_key_file_is_read_up_to_the_limit() {
        let path = std::env::temp_dir().join(format!("svir-key-{}", std::process::id()));
        let read = |content: &[u8]| {
            std::fs::write(&path, content).unwrap();
            Key::File(path.clone()).resolve()
        };
        let limit = KEY_FILE_LIMIT as usize;

        assert_eq!(&*read(b"secret-key\n").unwrap().unwrap().0, "secret-key");
        assert!(read(&vec![b'k'; limit]).is_ok());
        let long = read(&vec![b'k'; limit + 1]).unwrap_err();
        let bytes = read(b"s3cret\xff").unwrap_err();
        std::fs::remove_file(&path).unwrap();

        assert_eq!(
            long.detail(),
            Some("the API key file is too large to be a key")
        );
        assert_eq!(bytes.detail(), Some("the API key file is not text"));
        // 115 is the first byte of the key, as a list of bytes prints it.
        assert!(!format!("{bytes:?}").contains("115"), "{bytes:?}");
    }

    /// Its size is 0, and it never ends.
    #[cfg(unix)]
    #[test]
    fn a_key_file_that_hides_its_size_is_held_to_the_limit_too() {
        let error = Key::File("/dev/zero".into()).resolve().unwrap_err();
        assert_eq!(
            error.detail(),
            Some("the API key file is too large to be a key")
        );
    }

    #[test]
    fn a_header_is_validated_and_never_shown() {
        let given = |pairs: &[(&str, &str)]| {
            headers(
                pairs
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            )
        };

        let kept = given(&[
            ("X-Title", "first"),
            ("x-gateway-key", "s3cret"),
            ("x-title", "app"),
        ])
        .unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept["x-title"], "app");
        assert!(kept.values().all(HeaderValue::is_sensitive));
        let shown = format!("{kept:?}");
        assert!(
            !shown.contains("s3cret") && !shown.contains("app"),
            "{shown}"
        );

        for name in RESERVED_HEADERS {
            let error = given(&[(&name.as_str().to_ascii_uppercase(), "x")]).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Config, "{name}");
        }
        for (name, value) in [
            ("x title", "s3cret"),
            ("", "s3cret"),
            ("x-title", "a\r\nx-injected: 1"),
            ("x-title", "caf\u{e9}"),
        ] {
            let error = given(&[(name, value)]).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Config, "{name:?} {value:?}");
            assert!(!format!("{error} {error:?}").contains(value), "{error:?}");
        }
    }

    #[test]
    fn the_streams_need_no_pinning_and_can_cross_threads() {
        fn movable<T: Send + Unpin + 'static>() {}
        movable::<EventStream>();
        movable::<RawStream>();
        movable::<Client>();
    }

    #[test]
    fn a_builder_shows_no_credentials_in_its_url() {
        for url in [
            "https://user:hunter2@example.com/v1",
            "https://example.com/v1?key=hunter2",
            "https://example.com/v1#hunter2",
        ] {
            let shown = format!("{:?}", Client::openai(url));
            assert!(!shown.contains("hunter2"), "{shown}");
        }

        let shown = format!("{:?}", Client::openai("http://127.0.0.1:1234"));
        assert!(shown.contains("http://127.0.0.1:1234"), "{shown}");
    }

    #[test]
    fn a_key_given_for_the_name_of_a_variable_is_not_shown() {
        let shown = |name: &str| Key::Env(name.into()).resolve().unwrap_err().to_string();

        assert!(shown("SVIR_TEST_KEY_THAT_IS_NOT_SET").contains("SVIR_TEST_KEY_THAT_IS_NOT_SET"));
        for key in ["sk-live-0123", "gsk_0123abc", "0123456789abcdef", ""] {
            let error = shown(key);
            assert!(error.contains("not a key"), "{error}");
            assert!(key.is_empty() || !error.contains(key), "{error}");
        }
    }

    #[test]
    fn a_listing_is_read_as_either_api_sends_it() {
        let models = openai_models(
            br#"{"object":"list","data":[{"id":"a","name":"A","x":[{}]},{"id":"b","name":null}]}"#,
        )
        .unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name.as_deref(), Some("A"));
        assert_eq!(models[1].name, None);

        let page = messages_page(
            br#"{"data":[{"type":"model","id":"a","display_name":"A"}],"has_more":true,"last_id":"a"}"#,
        )
        .unwrap();
        assert_eq!(page.models[0].name.as_deref(), Some("A"));
        assert_eq!(page.last.as_deref(), Some("a"));

        // A page that is the last one may say so, or name its last model, or neither.
        for end in [r#""has_more":false,"last_id":"a""#, r#""last_id":null"#] {
            let page = messages_page(format!(r#"{{"data":[],{end}}}"#).as_bytes()).unwrap();
            assert_eq!(page.last, None);
        }

        for not_one in ["{}", r#"{"data":{}}"#, r#"{"data":[{"name":"A"}]}"#, "nope"] {
            let error = openai_models(not_one.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Protocol, "{not_one}");
            assert!(messages_page(not_one.as_bytes()).is_err(), "{not_one}");
        }
        assert!(messages_page(br#"{"data":[],"has_more":true}"#).is_err());
    }
}
