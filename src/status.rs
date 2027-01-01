//! What a response status means, and what the server said about it.

use std::time::{Duration, SystemTime};

use hyper::header::{DATE, RETRY_AFTER};
use serde_json::Value;

use crate::{
    Error, ErrorKind, date, error,
    http::{HttpResponse, WITHHELD},
    overflow,
    wire::{CODE, ERROR, MESSAGE},
};

/// A retry delay the server asks for is honored up to this.
const RETRY_AFTER_LIMIT: Duration = Duration::from_secs(30);

/// The retry delay in milliseconds, which the OpenAI and Anthropic APIs may send next to
/// `Retry-After` or in its place (D64).
const RETRY_AFTER_MS: &str = "retry-after-ms";

/// The server's own verdict on retrying, `true` or `false`, whatever the status (D64).
const SHOULD_RETRY: &str = "x-should-retry";

/// The headers a provider names the response by, in the order they are read: the Messages
/// API's, then the OpenAI APIs' (D65).
const REQUEST_ID: [&str; 2] = ["request-id", "x-request-id"];

/// The `error.code` of a prompt the server's content filter blocked.
const FILTERED: &str = "content_filter";

/// Where a server that reports no `error` says what went wrong, and the message of each
/// validation error when it is a list of them (D44).
const DETAIL: &str = "detail";
const DETAIL_MESSAGE: &str = "msg";

/// The shortest credential looked for in the server's words. A shorter one is a placeholder, such
/// as a local server takes, and may be a word of the message.
const SHORTEST_SECRET: usize = 16;

/// The media type of an answer stream.
pub(crate) const EVENT_STREAM: &str = "text/event-stream";

/// The media type of a request body, and of an error a server explains.
pub(crate) const JSON: &str = "application/json";

/// Whether the kind of this status depends on the response body: a rejected request may be a
/// context overflow or a blocked prompt, which only the body tells.
pub(crate) fn kind_is_in_body(status: u16) -> bool {
    matches!(status, 400 | 413 | 422)
}

/// The delay a response asks for: its `retry-after-ms`, or else its `Retry-After`, given its
/// `Date` (D62, D64).
pub(crate) fn retry_after<B>(response: &HttpResponse<B>) -> Option<Duration> {
    response
        .header(RETRY_AFTER_MS)
        .and_then(milliseconds)
        .or_else(|| {
            let value = response.header(RETRY_AFTER.as_str())?;
            delay(value, response.header(DATE.as_str()), SystemTime::now())
        })
}

/// A `retry-after-ms`: a number of milliseconds, a decimal one too, capped at 30 seconds.
fn milliseconds(value: &str) -> Option<Duration> {
    let millis = value.trim().parse::<f64>().ok()?;
    if !millis.is_finite() || millis < 0.0 {
        return None;
    }

    let limit = RETRY_AFTER_LIMIT.as_secs_f64();
    Some(Duration::from_secs_f64((millis / 1000.0).min(limit)))
}

/// What a response's `x-should-retry` says, if it says `true` or `false` (D64).
pub(crate) fn should_retry<B>(response: &HttpResponse<B>) -> Option<bool> {
    let value = response.header(SHOULD_RETRY)?.trim();
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// The provider's ID of a response, the first of its ID headers that is usable (D65). Checked
/// before it is copied, so that only an ID that is kept allocates.
pub(crate) fn request_id<B>(response: &HttpResponse<B>) -> Option<Box<str>> {
    REQUEST_ID
        .iter()
        .filter_map(|name| response.header(name))
        .map(str::trim)
        .find(|id| error::is_request_id(id))
        .map(Box::from)
}

/// A `Retry-After` in seconds, or as an HTTP date counted from the response's `Date`, which
/// the server's own clock wrote, or from `now` when there is none that parses. A date already
/// past is no wait at all. Either is capped at 30 seconds.
fn delay(value: &str, date: Option<&str>, now: SystemTime) -> Option<Duration> {
    let value = value.trim();

    let delay = match value.parse::<u64>() {
        Ok(seconds) => Duration::from_secs(seconds),
        Err(_) => {
            let until = date::parse(value)?;
            let from = date
                .and_then(|date| date::parse(date.trim()))
                .unwrap_or(now);
            until.duration_since(from).unwrap_or_default()
        }
    };

    Some(delay.min(RETRY_AFTER_LIMIT))
}

/// The error for a response that is not a success, with the delay its `Retry-After` asks for.
/// `secrets` are the credentials the request carried: a server may repeat the one it refused, and
/// its message may be shown to a user.
pub(crate) fn classify<'a>(
    status: u16,
    retry_after: Option<Duration>,
    body: &[u8],
    secrets: impl IntoIterator<Item = &'a str>,
) -> Error {
    let parsed = serde_json::from_slice::<Value>(body).ok();
    let reported = parsed.as_ref().and_then(|body| body.get(ERROR));

    // The server's own words: the message of a JSON error, its detail when it reports no error,
    // or a plain-text body as it is.
    let message = match &parsed {
        Some(body) => reported
            .map(|error| error.get(MESSAGE).unwrap_or(error))
            .or_else(|| detail(body))
            .and_then(Value::as_str)
            .map(str::to_owned),
        None => std::str::from_utf8(body)
            .ok()
            .map(|text| text.trim().to_owned()),
    };

    // A rejected request is a blocked prompt when its error code says so (D36), and an overflow
    // when its error names one, or its message says so (D30).
    let filtered = || {
        reported
            .and_then(|error| error.get(CODE))
            .and_then(Value::as_str)
            == Some(FILTERED)
    };
    let overflowed = || {
        reported.is_some_and(overflow::is_overflow)
            || message.as_deref().is_some_and(overflow::says_overflow)
    };

    let kind = match status {
        401 | 403 => ErrorKind::Authentication,
        429 => ErrorKind::RateLimited,
        408 | 504 => ErrorKind::Timeout,
        // A conflict on the server's side passes (D64); 529 is the Messages API's overload.
        409 | 500 | 502 | 503 | 529 => ErrorKind::Transport,
        400 | 413 | 422 if filtered() => ErrorKind::ContentFilter,
        400 | 413 | 422 if overflowed() => ErrorKind::ContextOverflow,
        _ => ErrorKind::Unsupported,
    };

    let mut error = Error::new(kind)
        .with_detail(format!("HTTP {status}"))
        .with_status(status);

    if let Some(delay) = retry_after {
        error = error.with_retry_after(delay);
    }

    match message.filter(|message| !message.is_empty()) {
        Some(message) => error.with_server_message(withhold(message, secrets)),
        None => error,
    }
}

/// `message` without the secrets in it. Each is looked for whole: a part of one, as a server that
/// masks a key shows it, stays.
fn withhold<'a>(message: String, secrets: impl IntoIterator<Item = &'a str>) -> String {
    secrets
        .into_iter()
        .filter(|secret| secret.len() >= SHORTEST_SECRET)
        .fold(message, |message, secret| message.replace(secret, WITHHELD))
}

/// What a body with no `error` says in its `detail`: a message, or the first of its validation
/// errors (D44).
fn detail(body: &Value) -> Option<&Value> {
    match body.get(DETAIL)? {
        Value::Array(errors) => errors.first()?.get(DETAIL_MESSAGE),
        detail => Some(detail),
    }
}

/// Whether a `Content-Type` is an event stream, whatever its parameters.
pub(crate) fn is_event_stream(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case(EVENT_STREAM))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(status: u16, body: &str) -> ErrorKind {
        classify(status, None, body.as_bytes(), []).kind()
    }

    #[test]
    fn statuses_map_to_kinds() {
        assert_eq!(kind(401, ""), ErrorKind::Authentication);
        assert_eq!(kind(403, ""), ErrorKind::Authentication);
        assert_eq!(kind(429, ""), ErrorKind::RateLimited);
        assert_eq!(kind(408, ""), ErrorKind::Timeout);
        assert_eq!(kind(504, ""), ErrorKind::Timeout);
        for status in [409, 500, 502, 503, 529] {
            assert_eq!(kind(status, ""), ErrorKind::Transport);
        }
        for status in [307, 404, 400, 422] {
            assert_eq!(kind(status, ""), ErrorKind::Unsupported);
        }
    }

    #[test]
    fn an_overflow_is_told_by_its_code() {
        let overflow = r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#;
        assert_eq!(kind(400, overflow), ErrorKind::ContextOverflow);
        assert_eq!(kind(413, overflow), ErrorKind::ContextOverflow);
        // The code means nothing on a status that is not a rejected request.
        assert_eq!(kind(500, overflow), ErrorKind::Transport);
    }

    #[test]
    fn an_overflow_is_told_by_its_type_or_its_message() {
        let typed = r#"{"error":{"code":400,"type":"exceed_context_size_error","message":"x"}}"#;
        let said = r#"{"error":{"message":"This model's maximum context length is 8192 tokens."}}"#;
        let bare = r#"{"error":"the request exceeds the available context size"}"#;
        let plain = "Input exceeds the context window\n";

        for body in [typed, said, bare, plain] {
            assert_eq!(kind(400, body), ErrorKind::ContextOverflow, "{body}");
            assert_eq!(kind(422, body), ErrorKind::ContextOverflow, "{body}");
            assert_eq!(kind(500, body), ErrorKind::Transport, "{body}");
            assert_eq!(kind(404, body), ErrorKind::Unsupported, "{body}");
        }
        assert_eq!(
            kind(400, r#"{"error":{"message":"bad field"}}"#),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn a_blocked_prompt_is_told_by_its_code() {
        let filtered = r#"{"error":{"message":"The response was filtered","type":null,"param":"prompt","code":"content_filter","status":400}}"#;
        assert_eq!(kind(400, filtered), ErrorKind::ContentFilter);
        assert_eq!(kind(422, filtered), ErrorKind::ContentFilter);
        // The code means nothing on a status that is not a rejected request.
        assert_eq!(kind(500, filtered), ErrorKind::Transport);

        // Only the code tells it: not the words, and not the type.
        let said = r#"{"error":{"message":"content_filter"}}"#;
        let typed = r#"{"error":{"type":"content_filter","message":"x"}}"#;
        assert_eq!(kind(400, said), ErrorKind::Unsupported);
        assert_eq!(kind(400, typed), ErrorKind::Unsupported);
        assert!(!classify(400, None, filtered.as_bytes(), []).is_retryable());
    }

    const SECOND: Duration = Duration::from_secs(1);

    /// The time an IMF-fixdate names, which the tests write by hand.
    fn at(text: &str) -> SystemTime {
        date::parse(text).unwrap()
    }

    #[test]
    fn retry_after_in_seconds_is_capped() {
        let now = at("Wed, 21 Oct 2037 07:00:00 GMT");
        let delay = |value| delay(value, None, now);

        assert_eq!(delay("2"), Some(2 * SECOND));
        assert_eq!(delay(" 2 "), Some(2 * SECOND));
        assert_eq!(delay("0"), Some(Duration::ZERO));
        assert_eq!(delay("120"), Some(30 * SECOND));
        assert_eq!(delay("-1"), None);
        assert_eq!(delay("soon"), None);
        assert_eq!(delay(""), None);
    }

    #[test]
    fn retry_after_as_a_date_counts_from_the_responses_date() {
        // The local clock is an hour behind the server's: the server's own Date tells the wait.
        let now = at("Wed, 21 Oct 2037 06:27:55 GMT");
        let until = "Wed, 21 Oct 2037 07:28:00 GMT";
        let delay = |date| delay(until, Some(date), now);

        assert_eq!(delay("Wed, 21 Oct 2037 07:27:55 GMT"), Some(5 * SECOND));
        assert_eq!(delay(" Wed, 21 Oct 2037 07:27:55 GMT "), Some(5 * SECOND));
        assert_eq!(delay("Wed, 21 Oct 2037 07:28:00 GMT"), Some(Duration::ZERO));
        assert_eq!(delay("Wed, 21 Oct 2037 07:29:00 GMT"), Some(Duration::ZERO));
        assert_eq!(delay("Wed, 21 Oct 2037 07:27:00 GMT"), Some(30 * SECOND));
    }

    #[test]
    fn retry_after_as_a_date_counts_from_now_without_a_date() {
        let until = "Wed, 21 Oct 2037 07:28:00 GMT";
        let delay = |date, now| delay(until, date, at(now));

        assert_eq!(
            delay(None, "Wed, 21 Oct 2037 07:27:50 GMT"),
            Some(10 * SECOND)
        );
        assert_eq!(
            delay(None, "Wed, 21 Oct 2037 07:30:00 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(
            delay(None, "Wed, 21 Oct 2037 06:00:00 GMT"),
            Some(30 * SECOND)
        );
        // A Date that does not parse is as good as none.
        assert_eq!(
            delay(Some("yesterday"), "Wed, 21 Oct 2037 07:27:50 GMT"),
            Some(10 * SECOND)
        );
    }

    #[test]
    fn retry_after_in_another_date_form_is_no_delay() {
        let now = at("Sun, 06 Nov 1994 08:00:00 GMT");
        let date = Some("Sun, 06 Nov 1994 08:00:00 GMT");

        assert_eq!(delay("Sunday, 06-Nov-94 08:49:37 GMT", date, now), None);
        assert_eq!(delay("Sun Nov  6 08:49:37 1994", date, now), None);
    }

    #[test]
    fn the_delay_is_on_the_error() {
        let error = classify(429, Some(2 * SECOND), b"", []);
        assert_eq!(error.retry_after(), Some(2 * SECOND));
        assert_eq!(classify(429, None, b"", []).retry_after(), None);

        // No Retry-After is no delay, whatever the Date says.
        let dated = response(&[("date", "Sun, 06 Nov 1994 08:00:00 GMT")]);
        assert_eq!(retry_after(&dated), None);
    }

    /// A response with these headers and no body.
    fn response(headers: &[(&str, &str)]) -> HttpResponse<()> {
        let headers = headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        HttpResponse::new(429, headers, ())
    }

    #[test]
    fn retry_after_ms_comes_first() {
        let delay = |headers: &[(&str, &str)]| retry_after(&response(headers));

        assert_eq!(
            delay(&[("retry-after-ms", "1500"), ("retry-after", "2")]),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            delay(&[("retry-after-ms", " 250.75 ")]),
            Some(Duration::from_micros(250_750))
        );
        assert_eq!(delay(&[("retry-after-ms", "0")]), Some(Duration::ZERO));
        assert_eq!(delay(&[("retry-after-ms", "120000")]), Some(30 * SECOND));
        assert_eq!(delay(&[("retry-after-ms", "1e400")]), None);

        // One that is not a number of milliseconds leaves the choice to Retry-After.
        for bad in ["-5", "soon", "", "NaN", "inf"] {
            let headers = [("retry-after-ms", bad), ("retry-after", "2")];
            assert_eq!(delay(&headers), Some(2 * SECOND), "{bad}");
        }
    }

    #[test]
    fn should_retry_is_true_or_false() {
        let verdict = |value| should_retry(&response(&[("x-should-retry", value)]));

        assert_eq!(verdict("true"), Some(true));
        assert_eq!(verdict(" TRUE "), Some(true));
        assert_eq!(verdict("false"), Some(false));
        assert_eq!(verdict("1"), None);
        assert_eq!(verdict(""), None);
        assert_eq!(should_retry(&response(&[])), None);
    }

    #[test]
    fn the_request_id_is_read_from_either_header() {
        let id = |headers: &[(&str, &str)]| request_id(&response(headers)).map(String::from);

        assert_eq!(id(&[("request-id", "req_1")]).as_deref(), Some("req_1"));
        assert_eq!(id(&[("x-request-id", " req_2 ")]).as_deref(), Some("req_2"));
        assert_eq!(
            id(&[("x-request-id", "req_2"), ("request-id", "req_1")]).as_deref(),
            Some("req_1")
        );
        // An unusable one gives way to the other.
        assert_eq!(
            id(&[("request-id", "req 1"), ("x-request-id", "req_2")]).as_deref(),
            Some("req_2")
        );
        assert_eq!(id(&[]), None);
    }

    #[test]
    fn the_servers_words_are_kept_behind_the_accessor() {
        let json = classify(400, None, br#"{"error":{"message":"bad field"}}"#, []);
        assert_eq!(json.server_message(), Some("bad field"));
        let text = classify(404, None, b" Model not loaded\n", []);
        assert_eq!(text.server_message(), Some("Model not loaded"));
        assert_eq!(
            text.to_string(),
            "the request or the response uses something svir cannot represent: HTTP 404"
        );
        assert_eq!(classify(500, None, b"", []).server_message(), None);
    }

    #[test]
    fn a_detail_is_the_servers_words_when_there_is_no_error() {
        let message = |status, body: &str| {
            classify(status, None, body.as_bytes(), [])
                .server_message()
                .map(str::to_owned)
        };

        let said = r#"{"detail":"Invalid tool_choice."}"#;
        let listed = r#"{"detail":[{"loc":["body"],"msg":"Field required"},{"msg":"second"}]}"#;
        assert_eq!(message(400, said).as_deref(), Some("Invalid tool_choice."));
        assert_eq!(message(422, listed).as_deref(), Some("Field required"));
        assert_eq!(message(422, r#"{"detail":[]}"#), None);
        assert_eq!(message(400, r#"{"detail":{"msg":"x"}}"#), None);

        // An error, when there is one, is what the server reported.
        let both = r#"{"error":{"message":"from error"},"detail":"from detail"}"#;
        assert_eq!(message(400, both).as_deref(), Some("from error"));

        let overflow =
            r#"{"detail":"Protected conversation exceeds the available context budget."}"#;
        assert_eq!(kind(400, overflow), ErrorKind::ContextOverflow);
        assert_eq!(kind(400, said), ErrorKind::Unsupported);
    }

    #[test]
    fn event_streams_are_recognized_with_parameters() {
        assert!(is_event_stream(Some("text/event-stream")));
        assert!(is_event_stream(Some("Text/Event-Stream; charset=utf-8")));
        assert!(!is_event_stream(Some("application/json")));
        assert!(!is_event_stream(None));
    }

    #[test]
    fn a_credential_the_server_repeats_is_withheld() {
        let message = |body: &str, secrets: &[&str]| {
            classify(401, None, body.as_bytes(), secrets.iter().copied())
                .server_message()
                .map(str::to_owned)
        };
        let key = "sk-0123456789abcdef";

        assert_eq!(
            message(&format!("bad key {key}, {key}"), &[key]).as_deref(),
            Some("bad key <withheld>, <withheld>")
        );
        // Masked by the server, or too short to be anything but a placeholder.
        assert_eq!(
            message("bad key sk-01***ef", &[key]).as_deref(),
            Some("bad key sk-01***ef")
        );
        assert_eq!(
            message("lm-studio is busy", &["lm-studio"]).as_deref(),
            Some("lm-studio is busy")
        );

        // Taken out before the message is cut to its limit, which would leave a part of it.
        let long = format!("{}{key}", "x".repeat(4096 - 8));
        assert!(!message(&long, &[key]).is_some_and(|message| message.contains("sk-")));
    }
}
