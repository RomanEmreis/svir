//! Errors: one type, a kind the caller can act on, and nothing that leaks.

use std::{borrow::Cow, error::Error as StdError, fmt, time::Duration};

use serde::{Deserialize, Serialize};

/// A `Result` whose error is [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The longest server message kept, in bytes. Longer ones are cut on a character boundary.
const SERVER_MESSAGE_LIMIT: usize = 4096;

/// The longest request ID kept, in bytes. A longer one is not an ID worth quoting, and is dropped.
const REQUEST_ID_LIMIT: usize = 256;

/// What went wrong, in terms a caller can act on, whatever the server.
///
/// [`is_retryable`](Self::is_retryable) says whether trying the same request again can succeed:
/// `Transport`, `Timeout`, `RateLimited`, and `TruncatedStream` are; the others need a change
/// first. The server can say otherwise for one response, which [`Error::is_retryable`] follows.
///
/// ```
/// use svir::ErrorKind;
///
/// assert!(ErrorKind::RateLimited.is_retryable());
/// assert!(!ErrorKind::ContextOverflow.is_retryable());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorKind {
    /// The model server could not be reached, or failed transiently (HTTP 409, 500, 502, 503,
    /// and the Messages API's 529).
    Transport,
    /// The model server did not answer in time (a client timeout, HTTP 408, 504).
    Timeout,
    /// The model server is rate limiting requests (HTTP 429).
    RateLimited,
    /// The stream ended before the answer was complete: the connection closed, or the stream
    /// stopped short of its end.
    TruncatedStream,
    /// The model server refused the credentials (HTTP 401, 403).
    Authentication,
    /// The request does not fit in the model's context: the server said so, in a rejection or
    /// inside the stream, or the client's own admission check found it before sending.
    ContextOverflow,
    /// The model server's content filter blocked the prompt. It is not retryable: the prompt has
    /// to change. An answer the filter stopped is not an error but
    /// [`FinishReason::ContentFilter`](crate::FinishReason::ContentFilter).
    ContentFilter,
    /// The model server sent a malformed or inconsistent response, such as tool calls that
    /// share an ID or a stream that is not valid for its wire API.
    Protocol,
    /// The model server reported a failure of its own while answering: an error inside the
    /// stream. Whether it will pass is not known, so it is not retryable.
    Server,
    /// The request or the response uses something svir cannot represent: a part a message's
    /// role cannot carry, a setting a wire API has no form for, input unknown in strict mode, a
    /// success that is not an event stream, or a status svir does not map, such as 404.
    Unsupported,
    /// The response exceeded a limit, one of [`Limits`](crate::Limits) or one of the fixed ones it
    /// lists.
    ResponseLimit,
    /// An attachment could not be sent: its file could not be read, is not a regular file, or
    /// changed after the body was built, the client does not read file paths, a text file is not UTF-8 or not the escaped length it declares, or an image
    /// has no media type. The detail says which, and [`Error::part`] which attachment.
    Attachment,
    /// The client configuration is invalid: the URL, the source of the API key, or a header.
    Config,
}

impl ErrorKind {
    /// Returns whether trying the same request again can succeed.
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::Transport | Self::Timeout | Self::RateLimited | Self::TruncatedStream
        )
    }

    const fn describe(self) -> &'static str {
        match self {
            Self::Transport => "could not reach the model server",
            Self::Timeout => "the model server did not answer in time",
            Self::RateLimited => "the model server is rate limiting requests",
            Self::TruncatedStream => "the stream ended before the answer was complete",
            Self::Authentication => "the model server refused the credentials",
            Self::ContextOverflow => "the request does not fit in the model's context",
            Self::ContentFilter => "the model server's content filter blocked the prompt",
            Self::Protocol => "the model server sent a malformed or inconsistent response",
            Self::Server => "the model server failed while answering",
            Self::Unsupported => "the request or the response uses something svir cannot represent",
            Self::ResponseLimit => "the response exceeded a configured limit",
            Self::Attachment => "an attachment could not be sent",
            Self::Config => "the client configuration is invalid",
        }
    }
}

/// An error from svir.
///
/// It never carries credentials, request URLs, or headers. The server's own message, when there
/// is one, is available through [`server_message`](Self::server_message) and left out of
/// `Display` and `Debug`, so it cannot reach a log or a journal by accident.
///
/// A caller acts on its [`kind`](Self::kind); `Display` is the kind's description, the detail
/// after it, and the provider's [request ID](Self::request_id) when there is one.
///
/// ```
/// use std::time::Duration;
/// use svir::{Error, ErrorKind};
///
/// let error = Error::new(ErrorKind::RateLimited)
///     .with_status(429)
///     .with_retry_after(Duration::from_secs(2))
///     .with_server_message("Slow down.");
///
/// assert!(error.is_retryable());
/// assert_eq!(error.to_string(), "the model server is rate limiting requests");
/// assert!(!format!("{error:?}").contains("Slow down."));
/// ```
pub struct Error {
    kind: ErrorKind,
    detail: Option<Cow<'static, str>>,
    /// The HTTP status of a response that was not a success.
    status: Option<u16>,
    retry_after: Option<Duration>,
    server_message: Option<Box<str>>,
    source: Option<Box<dyn StdError + Send + Sync>>,
    /// The request never reached the server.
    unsent: bool,
    /// The message and the part of the request the failure is about.
    part: Option<(usize, usize)>,
    /// What the server said of retrying, in place of the kind's verdict.
    retryable: Option<bool>,
    /// The provider's ID of the response.
    request_id: Option<Box<str>>,
}

impl Error {
    /// Creates an error of this kind, with nothing else: for a layer, a tool set, or a backend
    /// of the caller's own.
    pub fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            detail: None,
            status: None,
            retry_after: None,
            server_message: None,
            source: None,
            unsent: false,
            part: None,
            retryable: None,
            request_id: None,
        }
    }

    /// Adds a description written by svir or by the caller, shown after the kind in `Display`.
    ///
    /// Never put text from the server here: use
    /// [`with_server_message`](Self::with_server_message).
    pub fn with_detail(mut self, detail: impl Into<Cow<'static, str>>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Adds the HTTP status of the response that was not a success.
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    /// Adds how long the server asked to wait before trying again.
    pub fn with_retry_after(mut self, delay: Duration) -> Self {
        self.retry_after = Some(delay);
        self
    }

    /// Adds the server's own message, cut to 4 KiB on a character boundary.
    pub fn with_server_message(mut self, message: impl Into<String>) -> Self {
        let mut message = message.into();
        if message.len() > SERVER_MESSAGE_LIMIT {
            let mut at = SERVER_MESSAGE_LIMIT;
            while !message.is_char_boundary(at) {
                at -= 1;
            }
            message.truncate(at);
        }
        self.server_message = Some(message.into_boxed_str());
        self
    }

    /// Adds the underlying error.
    pub fn with_source(mut self, source: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Marks the failure as one where the request never reached the server, such as a refused or
    /// timed-out connection. Sending the request again then cannot repeat anything.
    pub fn with_unsent(mut self) -> Self {
        self.unsent = true;
        self
    }

    /// Adds which part of the request the failure is about: the index of its message in
    /// `request.messages`, and of the part in that message's `parts`.
    pub fn with_part(mut self, message: usize, part: usize) -> Self {
        self.part = Some((message, part));
        self
    }

    /// Sets whether trying the same request again can succeed, in place of what the kind says:
    /// what the server said of it, with `x-should-retry`. The kind stays as it is.
    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = Some(retryable);
        self
    }

    /// Adds the provider's ID of the response, which its support asks for. An ID that is not
    /// visible ASCII, or is longer than 256 bytes, is not kept.
    pub fn with_request_id(mut self, id: impl Into<String>) -> Self {
        let id = id.into();
        self.request_id = is_request_id(&id).then(|| id.into_boxed_str());
        self
    }

    /// Returns what went wrong.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns whether trying the same request again can succeed: what the server said, with
    /// `x-should-retry`, if it did, and otherwise what the error's kind says.
    ///
    /// ```
    /// use svir::{Error, ErrorKind};
    ///
    /// assert!(Error::new(ErrorKind::Transport).is_retryable());
    /// assert!(!Error::new(ErrorKind::Transport).with_retryable(false).is_retryable());
    /// ```
    pub fn is_retryable(&self) -> bool {
        self.retryable.unwrap_or(self.kind.is_retryable())
    }

    /// Returns whether the request never reached the server: the connection could not be
    /// made. Such a request can always be sent again.
    pub fn is_unsent(&self) -> bool {
        self.unsent
    }

    /// Returns the HTTP status of the response, when the failure is one: the server answered
    /// with a status that is not a success. `None` for everything else, including a failure
    /// inside a stream that began with `200`.
    ///
    /// For a proxy that passes the upstream status on. Everything else should act on
    /// [`kind`](Self::kind), which means the same whatever the server.
    pub fn status(&self) -> Option<u16> {
        self.status
    }

    /// Returns how long the server asked to wait before trying again, if it said, with
    /// `retry-after-ms` or `Retry-After`: at most 30 seconds.
    pub fn retry_after(&self) -> Option<Duration> {
        self.retry_after
    }

    /// Returns the server's own message, if it sent one, cut to 4 KiB: for showing to a person,
    /// not for logging.
    ///
    /// The API key and the values of headers the caller added are withheld where the message of an
    /// error response repeats them whole. A part of a key, as a server that masks it shows, stays.
    pub fn server_message(&self) -> Option<&str> {
        self.server_message.as_deref()
    }

    /// Returns the description added with [`with_detail`](Self::with_detail), if any: what svir
    /// says of the failure, such as which attachment check failed.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// Returns which part of the request the failure is about, as `(message, part)`: the index
    /// of the message in `request.messages`, and of the part in that message's `parts`, both
    /// from 0.
    ///
    /// svir sets it on every [`ErrorKind::Attachment`] it raises, so that with several files,
    /// in the last message or earlier in the conversation, the application can tell which one
    /// failed and name it to the person itself. It is the part's place in the request, whatever
    /// order the body writes attachments in. The system prompt is not a message.
    pub fn part(&self) -> Option<(usize, usize)> {
        self.part
    }

    /// Returns the provider's ID of the response, which its support asks for when something went
    /// wrong: its `request-id` or `x-request-id` header. Set on every error after a response
    /// arrived, an error inside the stream included; `None` before one, or when the server sends
    /// none.
    ///
    /// The ID reveals nothing of the request, so it is shown in `Display` and `Debug`.
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// Adds the request ID of the response the error came with, unless it already has one.
    #[cfg(feature = "client")]
    pub(crate) fn or_request_id(mut self, id: Option<&str>) -> Self {
        if self.request_id.is_none() {
            self.request_id = id.map(Box::from);
        }
        self
    }
}

/// Whether a request ID is kept: visible ASCII, and not too long to be an ID.
pub(crate) fn is_request_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= REQUEST_ID_LIMIT && id.bytes().all(|byte| byte.is_ascii_graphic())
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Self::new(kind)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.describe())?;
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        if let Some(id) = &self.request_id {
            write!(f, " (request {id})")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Error");
        out.field("kind", &self.kind);
        if let Some(detail) = &self.detail {
            out.field("detail", detail);
        }
        if let Some(status) = &self.status {
            out.field("status", status);
        }
        if let Some(delay) = &self.retry_after {
            out.field("retry_after", delay);
        }
        if let Some(message) = &self.server_message {
            out.field(
                "server_message",
                &format_args!("<{} bytes withheld>", message.len()),
            );
        }
        if self.unsent {
            out.field("unsent", &true);
        }
        if let Some(part) = &self.part {
            out.field("part", part);
        }
        if let Some(retryable) = &self.retryable {
            out.field("retryable", retryable);
        }
        if let Some(id) = &self.request_id {
            out.field("request_id", id);
        }
        if let Some(source) = &self.source {
            out.field("source", source);
        }
        out.finish()
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn StdError + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_kinds_are_exactly_the_transient_ones() {
        use ErrorKind::*;
        let retryable = [Transport, Timeout, RateLimited, TruncatedStream];
        let not_retryable = [
            Authentication,
            ContextOverflow,
            ContentFilter,
            Protocol,
            Server,
            Unsupported,
            ResponseLimit,
            Attachment,
            Config,
        ];
        assert!(retryable.iter().all(|k| k.is_retryable()));
        assert!(not_retryable.iter().all(|k| !k.is_retryable()));
    }

    #[test]
    fn the_server_message_stays_out_of_display_and_debug() {
        let error = Error::new(ErrorKind::Unsupported)
            .with_detail("status 404")
            .with_server_message("Model not loaded: secret-server-detail");

        assert_eq!(
            error.server_message(),
            Some("Model not loaded: secret-server-detail")
        );
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("secret-server-detail"), "{shown}");
        assert!(shown.contains("status 404"), "{shown}");
        assert!(shown.contains("bytes withheld"), "{shown}");
    }

    #[test]
    fn a_long_server_message_is_cut_on_a_character_boundary() {
        // Three-byte characters, so 4096 falls inside one.
        let message = "\u{20ac}".repeat(2000);
        let error = Error::new(ErrorKind::Protocol).with_server_message(message);
        let kept = error.server_message().unwrap();
        assert_eq!(kept.len(), 4095);
        assert!(kept.chars().all(|c| c == '\u{20ac}'));
    }

    #[test]
    fn display_is_the_kind_then_the_detail() {
        let error = Error::new(ErrorKind::RateLimited)
            .with_retry_after(Duration::from_secs(2))
            .with_detail("HTTP 429");
        assert_eq!(
            error.to_string(),
            "the model server is rate limiting requests: HTTP 429"
        );
        assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
        assert!(error.is_retryable());
    }

    #[test]
    fn the_status_is_kept_and_shown() {
        let error = Error::new(ErrorKind::Authentication).with_status(401);
        assert_eq!(error.status(), Some(401));
        assert!(format!("{error:?}").contains("status: 401"));
        assert_eq!(Error::new(ErrorKind::Timeout).status(), None);
    }

    #[test]
    fn the_part_is_kept_and_shown_in_debug_only() {
        let error = Error::new(ErrorKind::Attachment)
            .with_detail("a text file is not UTF-8")
            .with_part(3, 1);

        assert_eq!(error.part(), Some((3, 1)));
        assert_eq!(
            error.to_string(),
            "an attachment could not be sent: a text file is not UTF-8"
        );
        assert!(format!("{error:?}").contains("part: (3, 1)"));
        assert_eq!(Error::new(ErrorKind::Attachment).part(), None);
    }

    #[test]
    fn the_server_can_say_otherwise_than_the_kind() {
        let error = Error::new(ErrorKind::Transport).with_retryable(false);
        assert!(!error.is_retryable());
        assert_eq!(error.kind(), ErrorKind::Transport);
        assert!(format!("{error:?}").contains("retryable: false"));

        let error = Error::new(ErrorKind::Unsupported).with_retryable(true);
        assert!(error.is_retryable());
        assert!(!Error::new(ErrorKind::Unsupported).is_retryable());
    }

    #[test]
    fn the_request_id_is_kept_and_shown() {
        let error = Error::new(ErrorKind::Transport)
            .with_detail("HTTP 500")
            .with_request_id("req_011CXa1");

        assert_eq!(error.request_id(), Some("req_011CXa1"));
        assert_eq!(
            error.to_string(),
            "could not reach the model server: HTTP 500 (request req_011CXa1)"
        );
        assert!(format!("{error:?}").contains("request_id: \"req_011CXa1\""));

        let bare = Error::new(ErrorKind::Server).with_request_id("req_1");
        assert_eq!(
            bare.to_string(),
            "the model server failed while answering (request req_1)"
        );
    }

    #[test]
    fn an_unusable_request_id_is_not_kept() {
        let id = |id: &str| {
            Error::new(ErrorKind::Server)
                .with_request_id(id)
                .request_id()
                .map(str::to_owned)
        };

        assert_eq!(id("req 1"), None);
        assert_eq!(id("req\n1"), None);
        assert_eq!(id("req_\u{e9}"), None);
        assert_eq!(id(""), None);
        assert_eq!(id(&"r".repeat(257)), None);
        assert_eq!(id(&"r".repeat(256)).map(|id| id.len()), Some(256));
    }

    #[cfg(feature = "client")]
    #[test]
    fn a_request_id_already_set_stays() {
        let error = Error::new(ErrorKind::Server)
            .with_request_id("first")
            .or_request_id(Some("second"));
        assert_eq!(error.request_id(), Some("first"));

        let error = Error::new(ErrorKind::Server).or_request_id(Some("second"));
        assert_eq!(error.request_id(), Some("second"));
    }

    #[test]
    fn the_source_is_chained() {
        let io = std::io::Error::new(std::io::ErrorKind::InvalidData, "size changed");
        let error = Error::new(ErrorKind::Attachment).with_source(io);
        assert_eq!(error.source().unwrap().to_string(), "size changed");
    }
}
