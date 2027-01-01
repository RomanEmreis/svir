//! `svir::testing`: each answer as the client of its wire API reads it, and the two players.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use svir::layer::Timeout;
use svir::prelude::*;
use svir::testing::{Answer, MockServer, Reply, Scripted};
use svir::{ClientBuilder, ToolCallDelta};

/// The three wire APIs, each with its way of writing an answer.
#[derive(Debug, Clone, Copy)]
enum Api {
    Chat,
    Responses,
    Messages,
}

const APIS: [Api; 3] = [Api::Chat, Api::Responses, Api::Messages];

impl Api {
    fn reply(self, answer: &Answer) -> Reply {
        match self {
            Api::Chat => Reply::openai(answer),
            Api::Responses => Reply::openai_responses(answer),
            Api::Messages => Reply::anthropic(answer),
        }
    }

    fn builder(self, url: &str) -> ClientBuilder {
        match self {
            Api::Chat => Client::openai(url),
            Api::Responses => Client::openai_responses(url),
            Api::Messages => Client::anthropic().base_url(url).api_key("test"),
        }
    }

    /// Plays `answer` on a scripted backend, in strict mode, and returns every item read.
    async fn play(self, answer: &Answer) -> Vec<Result<Event, Error>> {
        let script = Scripted::new([self.reply(answer)]);
        let client = self
            .builder("http://127.0.0.1:1")
            .http(script)
            .build()
            .unwrap();

        let mut stream = client.stream(request()).await.unwrap();
        let mut items = Vec::new();
        while let Some(item) = stream.next().await {
            items.push(item);
        }

        items
    }

    async fn complete(self, answer: &Answer) -> Result<Completion, Error> {
        let items = self.play(answer).await;
        match items.into_iter().last().unwrap() {
            Ok(Event::Completed(done)) => Ok(done),
            Ok(other) => panic!("{self:?}: the last item is {other:?}"),
            Err(error) => Err(error),
        }
    }
}

fn request() -> Request {
    Request::new("m").max_tokens(64).user("hi")
}

fn texts(items: &[Result<Event, Error>]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Ok(Event::Text(text)) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_text_answer_arrives_in_its_pieces() {
    let answer = Answer::new().text("Hel").text("lo.").usage(10, 2);
    for api in APIS {
        let items = api.play(&answer).await;
        assert_eq!(texts(&items), ["Hel", "lo."], "{api:?}");

        let Some(Ok(Event::Completed(done))) = items.last() else {
            panic!("{api:?}: {items:?}");
        };
        assert_eq!(done.finish, FinishReason::Stop, "{api:?}");
        assert_eq!(done.text, "Hello.", "{api:?}");
        let usage = done.usage.unwrap();
        assert_eq!((usage.input, usage.output), (10, 2), "{api:?}");
    }
}

#[tokio::test]
async fn reasoning_comes_before_the_text_as_each_api_carries_it() {
    let answer = Answer::new()
        .reasoning("Think")
        .reasoning(" hard.")
        .text("Ok.");
    for api in APIS {
        let done = api.complete(&answer).await.unwrap();
        assert_eq!(done.text, "Ok.", "{api:?}");
        assert_eq!(done.reasoning.len(), 1, "{api:?}: {done:?}");
        assert_eq!(done.reasoning[0].text, "Think hard.", "{api:?}");
    }
}

#[tokio::test]
async fn tool_calls_finish_the_answer_for_their_results() {
    let answer = Answer::new()
        .text("Let me check.")
        .tool_call("call-1", "lookup", r#"{"city":"Paris"}"#)
        .tool_call("call-2", "now", "{}");
    for api in APIS {
        let done = api.complete(&answer).await.unwrap();
        assert_eq!(done.finish, FinishReason::ToolCalls, "{api:?}");
        assert_eq!(done.text, "Let me check.", "{api:?}");
        let calls: Vec<_> = done
            .calls
            .iter()
            .map(|call| {
                (
                    call.id.as_str(),
                    call.name.as_str(),
                    call.arguments.as_str(),
                )
            })
            .collect();
        assert_eq!(
            calls,
            [
                ("call-1", "lookup", r#"{"city":"Paris"}"#),
                ("call-2", "now", "{}")
            ],
            "{api:?}"
        );
    }
}

#[tokio::test]
async fn an_answer_cut_off_keeps_its_calls_apart() {
    let answer = Answer::new()
        .text("Hi")
        .tool_call("call-1", "lookup", r#"{"city":"#)
        .length();
    for api in APIS {
        let done = api.complete(&answer).await.unwrap();
        assert_eq!(done.finish, FinishReason::Length, "{api:?}");
        assert_eq!(done.text, "Hi", "{api:?}");
        assert!(done.calls.is_empty(), "{api:?}");
        let mut cut = ToolCallDelta::new(0, r#"{"city":"#);
        cut.id = Some("call-1".to_owned());
        cut.name = Some("lookup".to_owned());
        assert_eq!(done.cut_calls, [cut], "{api:?}");
    }
}

#[tokio::test]
async fn an_error_inside_the_stream_fails_it_after_the_text() {
    let answer = Answer::new().text("Par").error("The model failed.");
    for api in APIS {
        let items = api.play(&answer).await;
        assert_eq!(texts(&items), ["Par"], "{api:?}");

        let Some(Err(error)) = items.last() else {
            panic!("{api:?}: {items:?}");
        };
        assert_eq!(error.kind(), ErrorKind::Server, "{api:?}");
        assert_eq!(error.server_message(), Some("The model failed."), "{api:?}");
    }
}

#[tokio::test]
async fn a_truncated_answer_is_a_truncated_stream() {
    let answer = Answer::new().text("Par").truncated();
    for api in APIS {
        let error = api.complete(&answer).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TruncatedStream, "{api:?}");
    }
}

#[tokio::test]
async fn an_empty_answer_is_complete() {
    for api in APIS {
        let done = api.complete(&Answer::new()).await.unwrap();
        assert_eq!(done.finish, FinishReason::Stop, "{api:?}");
        assert_eq!(done.text, "", "{api:?}");
    }
}

#[tokio::test]
async fn a_wait_holds_back_what_follows() {
    let answer = Answer::new()
        .text("a")
        .wait(Duration::from_millis(300))
        .text("b");
    for api in APIS {
        let script = Scripted::new([api.reply(&answer)]);
        let client = api
            .builder("http://127.0.0.1:1")
            .idle_timeout(Duration::from_millis(100))
            .http(script)
            .build()
            .unwrap();

        let mut stream = client.stream(request()).await.unwrap();
        assert!(
            matches!(stream.next().await, Some(Ok(Event::Text(text))) if text == "a"),
            "{api:?}"
        );
        let error = stream.next().await.unwrap().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Timeout, "{api:?}");
    }
}

#[tokio::test]
async fn the_server_records_what_it_received_and_answers_beyond_the_script_with_500() {
    let server = MockServer::start([Reply::openai(&Answer::new().text("pong"))])
        .await
        .unwrap();
    let client = Client::openai(server.url())
        .api_key("secret")
        .build()
        .unwrap();

    assert_eq!(client.complete(request()).await.unwrap().text, "pong");
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.status(), Some(500));

    let received = server.requests();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0].method, "POST");
    assert_eq!(received[0].path, "/v1/chat/completions");
    assert_eq!(received[0].header("authorization"), Some("Bearer secret"));
    assert_eq!(received[0].json().unwrap()["messages"][0]["content"], "hi");
}

#[tokio::test]
async fn both_players_see_a_stalled_answer_let_go() {
    let stalled = || Reply::openai(&Answer::new().text("a").truncated()).stall();

    let server = MockServer::start([stalled()]).await.unwrap();
    let client = Client::openai(server.url()).build().unwrap();
    let mut stream = client.stream(request()).await.unwrap();
    assert!(matches!(stream.next().await, Some(Ok(Event::Text(_)))));
    assert_eq!(server.closed(), 0);
    drop(stream);
    assert!(server.closed_within(Duration::from_secs(1)).await);

    let script = Scripted::new([stalled()]);
    let client = Client::openai("http://127.0.0.1:1")
        .http(script.clone())
        .build()
        .unwrap();
    let mut stream = client.stream(request()).await.unwrap();
    assert!(matches!(stream.next().await, Some(Ok(Event::Text(_)))));
    assert_eq!(script.closed(), 0);
    drop(stream);
    assert_eq!(script.closed(), 1);
}

#[tokio::test]
async fn the_server_sees_an_answer_let_go_while_it_waits() {
    let answer = Answer::new()
        .text("a")
        .wait(Duration::from_secs(60))
        .text("b");
    let server = MockServer::start([Reply::openai(&answer)]).await.unwrap();
    let client = Client::openai(server.url()).build().unwrap();

    let mut stream = client.stream(request()).await.unwrap();
    assert!(matches!(stream.next().await, Some(Ok(Event::Text(_)))));
    drop(stream);
    assert!(server.closed_within(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn an_answer_read_to_its_end_is_not_counted_as_closed() {
    let script = Scripted::new([Reply::openai(&Answer::new().text("a"))]);
    let client = Client::openai("http://127.0.0.1:1")
        .http(script.clone())
        .build()
        .unwrap();

    client.complete(request()).await.unwrap();
    assert_eq!(script.closed(), 0);
}

#[tokio::test]
async fn a_hanging_server_times_out() {
    let server = MockServer::start([Reply::hang()]).await.unwrap();
    let client = Client::openai(server.url())
        .idle_timeout(Duration::from_millis(100))
        .build()
        .unwrap();

    let start = Instant::now();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(server.requests().len(), 1);
    assert!(server.closed_within(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn a_hanging_backend_sees_the_request_let_go() {
    let script = Scripted::new([Reply::hang()]);
    let client = Client::openai("http://127.0.0.1:1")
        .http(script.clone())
        .layer(Timeout::first_token(Duration::from_millis(100)))
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert_eq!(script.requests().len(), 1);
    assert_eq!(script.closed(), 1);
}

#[tokio::test]
async fn a_refused_request_fails_without_reaching_the_server() {
    let script = Scripted::new([Reply::refuse()]);
    let client = Client::openai("http://127.0.0.1:1")
        .http(script.clone())
        .build()
        .unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(error.is_unsent());
    assert!(script.requests().is_empty());

    let server = MockServer::start([Reply::refuse()]).await.unwrap();
    let client = Client::openai(server.url()).build().unwrap();
    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_status_reply_carries_its_headers_and_body() {
    let script = Scripted::new([
        Reply::status(429).header("Retry-After", "2"),
        Reply::status(400).json(r#"{"error":{"message":"bad request"}}"#),
    ]);
    let client = Client::openai("http://127.0.0.1:1")
        .http(script)
        .build()
        .unwrap();

    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));

    let error = client.complete(request()).await.unwrap_err();
    assert_eq!(error.status(), Some(400));
    assert_eq!(error.server_message(), Some("bad request"));
}

#[tokio::test]
async fn a_received_request_shows_no_credentials() {
    let backend = Scripted::new([Reply::openai(&Answer::new().text("ok"))]);
    let client = Client::openai("http://127.0.0.1:1")
        .api_key("a-real-key")
        .header("x-gateway-key", "another-key")
        .http(backend.clone())
        .build()
        .unwrap();
    client.complete(Request::new("m").user("hi")).await.unwrap();

    let received = &backend.requests()[0];
    assert_eq!(received.header("authorization"), Some("Bearer a-real-key"));
    let shown = format!("{received:?}");
    assert!(shown.contains("x-gateway-key") && shown.contains("application/json"));
    assert!(
        !shown.contains("a-real-key") && !shown.contains("another-key"),
        "{shown}"
    );
}
