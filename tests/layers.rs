//! Layers around a call, against a scripted backend.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use svir::layer::{Retry, Timeout};
use svir::prelude::*;
use svir::testing::{Answer, Reply, Scripted};

const MS: Duration = Duration::from_millis(1);

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn pong() -> Reply {
    Reply::openai(&Answer::new().text("pong"))
}

fn request() -> Request {
    Request::new("m").user("ping")
}

/// A script, and how many of its replies were played.
struct Script {
    backend: Scripted,
    length: usize,
}

impl Script {
    fn new<const N: usize>(replies: [Reply; N]) -> Self {
        Self {
            backend: Scripted::new(replies),
            length: N,
        }
    }

    /// How many times the client sent, refused requests included.
    fn calls(&self) -> usize {
        self.length - self.backend.remaining()
    }

    fn client(&self) -> svir::ClientBuilder<Scripted> {
        Client::openai("http://127.0.0.1:1")
            .include_usage(false)
            .http(self.backend.clone())
    }
}

#[tokio::test]
async fn retry_connect_retries_what_never_reached_the_server() {
    let script = Script::new([Reply::refuse(), Reply::refuse(), pong()]);
    let client = script
        .client()
        .layer(Retry::connect(3).backoff(MS))
        .build()
        .unwrap();

    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    assert_eq!(script.calls(), 3);
}

#[tokio::test]
async fn retry_connect_leaves_a_server_error_alone() {
    let script = Script::new([Reply::status(503), pong()]);
    let client = script
        .client()
        .layer(Retry::connect(3).backoff(MS))
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert_eq!(script.calls(), 1);
}

#[tokio::test]
async fn retry_transient_retries_what_may_pass_and_nothing_else() {
    let script = Script::new([
        Reply::status(503),
        Reply::status(429).header("retry-after", "0"),
        Reply::refuse(),
        pong(),
    ]);
    let client = script
        .client()
        .layer(Retry::transient(5).backoff(MS))
        .build()
        .unwrap();
    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    assert_eq!(script.calls(), 4);

    let script = Script::new([Reply::status(401), pong()]);
    let client = script
        .client()
        .layer(Retry::transient(5).backoff(MS))
        .build()
        .unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Authentication);
    assert_eq!(script.calls(), 1);
}

#[tokio::test]
async fn retry_transient_follows_the_servers_verdict() {
    // Retryable by its status, but the server says not to; then a conflict, which passes.
    let script = Script::new([Reply::status(503).header("x-should-retry", "false"), pong()]);
    let client = script
        .client()
        .layer(Retry::transient(5).backoff(MS))
        .build()
        .unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(!error.is_retryable());
    assert_eq!(script.calls(), 1);

    let script = Script::new([
        Reply::status(400).header("x-should-retry", "true"),
        Reply::status(409),
        pong(),
    ]);
    let client = script
        .client()
        .layer(Retry::transient(5).backoff(MS))
        .build()
        .unwrap();
    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    assert_eq!(script.calls(), 3);
}

#[tokio::test]
async fn retry_connect_is_not_widened_by_the_server() {
    // The request reached the server: `connect` promises only requests that never did.
    let script = Script::new([Reply::status(400).header("x-should-retry", "true"), pong()]);
    let client = script
        .client()
        .layer(Retry::connect(3).backoff(MS))
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert!(error.is_retryable());
    assert_eq!(script.calls(), 1);
}

#[tokio::test]
async fn the_request_id_is_the_last_attempts() {
    let script = Script::new([
        Reply::status(503).header("x-request-id", "req_1"),
        pong().header("x-request-id", "req_2"),
    ]);
    let client = script
        .client()
        .layer(Retry::transient(1).backoff(MS))
        .build()
        .unwrap();

    let stream = client.stream(request()).await.unwrap();
    assert_eq!(stream.request_id(), Some("req_2"));
    let done = stream.completion().await.unwrap();
    assert_eq!(done.request_id.as_deref(), Some("req_2"));

    let script = Script::new([Reply::status(503).header("x-request-id", "req_3")]);
    let client = script.client().build().unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.request_id(), Some("req_3"));
    assert!(error.to_string().ends_with("(request req_3)"), "{error}");
}

#[tokio::test]
async fn a_raw_stream_that_stalls_names_its_response() {
    // `send` passes no layers and no decoder: the raw stream itself names the response.
    let reply = Reply::sse("data: {}\n\n")
        .header("x-request-id", "req_4")
        .stall();
    let script = Script::new([reply]);
    let client = script.client().idle_timeout(ms(50)).build().unwrap();

    let mut raw = client.send(request()).await.unwrap();
    assert_eq!(raw.request_id(), Some("req_4"));
    let error = loop {
        match raw.next().await {
            Some(Ok(_)) => continue,
            Some(Err(error)) => break error,
            None => panic!("the stream ended without an error"),
        }
    };
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert_eq!(error.request_id(), Some("req_4"));
}

#[tokio::test]
async fn retry_gives_up_after_its_retries() {
    let script = Script::new([Reply::refuse(), Reply::refuse(), Reply::refuse(), pong()]);
    let client = script
        .client()
        .layer(Retry::connect(2).backoff(MS))
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert!(error.is_unsent());
    assert_eq!(script.calls(), 3);
}

#[tokio::test]
async fn nothing_is_retried_once_the_answer_has_started() {
    // The stream ends after some text, with no [DONE]: a retryable error, but too late to retry.
    let script = Script::new([
        Reply::openai(&Answer::new().text("par").truncated()),
        pong(),
    ]);
    let client = script
        .client()
        .layer(Retry::transient(3).backoff(MS))
        .build()
        .unwrap();

    let mut stream = client.stream(request()).await.unwrap();
    assert!(matches!(stream.next().await, Some(Ok(Event::Text(t))) if t == "par"));
    let error = stream.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TruncatedStream);
    assert_eq!(script.calls(), 1);
}

#[tokio::test]
async fn the_first_layer_added_is_the_outermost() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let note = |label: &'static str| {
        let order = order.clone();
        move |request: Request, next: svir::layer::Next<Scripted>| {
            let order = order.clone();
            async move {
                order.lock().unwrap().push(format!("{label} in"));
                let answer = next.run(request).await;
                order.lock().unwrap().push(format!("{label} out"));
                answer
            }
        }
    };

    let script = Script::new([pong()]);
    let client = script
        .client()
        .wrap(note("outer"))
        .wrap(note("inner"))
        .build()
        .unwrap();
    client.complete(request()).await.unwrap();

    assert_eq!(
        *order.lock().unwrap(),
        ["outer in", "inner in", "inner out", "outer out"]
    );
}

#[tokio::test]
async fn a_layer_can_change_the_request_and_watch_the_answer() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let watch = seen.clone();

    let script = Script::new([pong()]);
    let client = script
        .client()
        .wrap(move |request, next| {
            let watch = watch.clone();
            async move {
                let stream = next.run(request.system("Be brief.")).await?;
                Ok(stream.inspect(move |item| {
                    let label = match item {
                        Ok(Event::Text(text)) => format!("text {text}"),
                        Ok(Event::Completed(done)) => format!("completed {}", done.text),
                        Ok(_) => "other".to_owned(),
                        Err(error) => format!("error {:?}", error.kind()),
                    };
                    watch.lock().unwrap().push(label);
                }))
            }
        })
        .build()
        .unwrap();

    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    assert_eq!(*seen.lock().unwrap(), ["text pong", "completed pong"]);
    let body = script.backend.requests()[0].json().unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Be brief.");
}

#[tokio::test]
async fn first_token_timeout_covers_the_wait_for_the_first_of_the_answer() {
    let limit = Timeout::first_token(Duration::from_millis(60));

    // The first token is late.
    let script = Script::new([Reply::openai(&Answer::new().wait(ms(300)).text("late"))]);
    let client = script.client().layer(limit).build().unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);

    // The first token is in time; what follows may take longer than the limit.
    let script = Script::new([Reply::openai(
        &Answer::new().text("a").wait(ms(150)).text("b"),
    )]);
    let client = script.client().layer(limit).build().unwrap();
    assert_eq!(client.complete(request()).await.unwrap().text, "ab");

    // No response at all.
    let script = Script::new([Reply::hang()]);
    let client = script.client().layer(limit).build().unwrap();
    let error = client.stream(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
}

#[tokio::test]
async fn total_timeout_covers_the_whole_answer() {
    let script = Script::new([Reply::openai(
        &Answer::new()
            .text("a")
            .wait(ms(40))
            .text("b")
            .wait(ms(300))
            .text("c"),
    )]);
    let client = script
        .client()
        .layer(Timeout::total(Duration::from_millis(120)))
        .build()
        .unwrap();

    let mut stream = client.stream(request()).await.unwrap();
    let mut text = String::new();
    let error = loop {
        match stream.next().await.unwrap() {
            Ok(Event::Text(delta)) => text.push_str(&delta),
            Ok(_) => {}
            Err(error) => break error,
        }
    };
    assert_eq!(text, "ab");
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(stream.next().await.is_none(), "an error ends the stream");
}

#[tokio::test]
async fn the_longest_duration_is_no_limit() {
    for limit in [Timeout::first_token, Timeout::idle, Timeout::total] {
        let script = Script::new([pong()]);
        let client = script
            .client()
            .idle_timeout(Duration::MAX)
            .layer(limit(Duration::MAX))
            .build()
            .unwrap();

        assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    }
}

#[tokio::test]
async fn idle_timeout_covers_silence_in_the_middle() {
    let script = Script::new([Reply::openai(
        &Answer::new().text("a").wait(ms(300)).text("b"),
    )]);
    let client = script
        .client()
        .layer(Timeout::idle(Duration::from_millis(60)))
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
}

#[tokio::test]
async fn the_backend_is_chosen_before_the_layers() {
    let script = Script::new([]);
    let error = Client::openai("http://127.0.0.1:1")
        .layer(Retry::connect(1))
        .http(script.backend)
        .build()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Config);
}

/// A subscriber that keeps how the field `model` was recorded.
#[cfg(feature = "tracing")]
#[derive(Clone, Default)]
struct Models(Arc<Mutex<Vec<&'static str>>>);

#[cfg(feature = "tracing")]
impl tracing::field::Visit for Models {
    fn record_str(&mut self, field: &tracing::field::Field, _: &str) {
        if field.name() == "model" {
            self.0.lock().unwrap().push("string");
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, _: &dyn std::fmt::Debug) {
        if field.name() == "model" {
            self.0.lock().unwrap().push("plain text");
        }
    }
}

#[cfg(feature = "tracing")]
impl tracing::Subscriber for Models {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("svir")
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

// One test for the layer: whether a subscriber is interested in an event is kept for the whole
// process, so a test beside it without a subscriber could turn its events off.
#[cfg(feature = "tracing")]
#[tokio::test]
async fn trace_passes_the_answer_through_and_records_the_model_as_a_string() {
    let models = Models::default();
    let guard = tracing::subscriber::set_default(models.clone());

    let script = Script::new([pong(), Reply::status(503), Reply::sse("")]);
    let client = script.client().layer(svir::layer::Trace).build().unwrap();
    // The caller's users may name the model. In a string, a line break is the subscriber's to
    // escape; in plain text it would begin a line of the log.
    let request = || Request::new("m\nforged").user("ping");

    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    assert!(client.complete(request()).await.is_err());
    assert!(client.complete(request()).await.is_err());
    drop(guard);

    // The start of each call, and the response and the end of those that got one.
    let recorded = models.0.lock().unwrap();
    assert_eq!(recorded.len(), 8, "{recorded:?}");
    assert!(recorded.iter().all(|how| *how == "string"), "{recorded:?}");
}
