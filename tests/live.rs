//! Runs against a real model server. Never part of the default run: every test is ignored.
//!
//! ```sh
//! SVIR_MODEL=<model> cargo test --test live -- --ignored --test-threads=1
//! ```
//!
//! `SVIR_URL` is the server, `http://127.0.0.1:1234` unless set. `SVIR_API=anthropic` speaks the
//! Messages API to it instead of Chat Completions, `SVIR_API=responses` the OpenAI Responses API,
//! and `SVIR_API_KEY`, when set, is the API key.
//! The model has to call tools and see images. One test at a time: a local server answers one
//! request at a time anyway.
//!
//! A model's words are not deterministic, so each test asks for something only a working round
//! trip can produce, and checks for that.

#![cfg(feature = "client")]
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use svir::Cache;
use svir::layer::Timeout;
use svir::prelude::*;

const IMAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/data/red-circle.png");

/// Whether the run speaks the wire API `name` names in `SVIR_API`.
fn speaks(name: &str) -> bool {
    std::env::var("SVIR_API").is_ok_and(|api| api == name)
}

/// Whether the run speaks the Messages API.
fn messages() -> bool {
    speaks("anthropic")
}

fn builder() -> svir::ClientBuilder {
    let url = std::env::var("SVIR_URL").unwrap_or_else(|_| "http://127.0.0.1:1234".to_owned());
    let builder = if messages() {
        Client::anthropic().base_url(url)
    } else if speaks("responses") {
        Client::openai_responses(url)
    } else {
        Client::openai(url)
    };

    match std::env::var("SVIR_API_KEY") {
        Ok(_) => builder.api_key_env("SVIR_API_KEY"),
        Err(_) => builder,
    }
}

fn client() -> Client {
    builder().build().unwrap()
}

fn request() -> Request {
    let model = std::env::var("SVIR_MODEL").expect("set SVIR_MODEL to a model the server has");
    let request = Request::new(model).reasoning(Effort::Low);

    // The Messages API needs max_tokens.
    if messages() {
        request.max_tokens(4096)
    } else {
        request
    }
}

fn said(answer: &Completion, word: &str) -> bool {
    answer.text.to_lowercase().contains(word)
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_whole_answer_has_usage_and_timing() {
    let answer = client()
        .complete(request().user("Reply with the single word: heron"))
        .await
        .unwrap();

    assert_eq!(answer.finish, FinishReason::Stop);
    assert!(said(&answer, "heron"), "{:?}", answer.text);
    assert!(answer.calls.is_empty());

    let usage = answer.usage.expect("usage is asked for by default");
    assert!(usage.input > 0 && usage.output > 0, "{usage:?}");
    assert!(answer.timing.is_some());
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_stream_is_the_answer_in_pieces() {
    let request = request().user("Count from one to five, in words.");
    let mut stream = client().stream(&request).await.unwrap();

    let mut text = String::new();
    let mut reasoning = String::new();
    let mut done = None;
    while let Some(event) = stream.next().await {
        assert!(done.is_none(), "the completion is the last event");

        match event.unwrap() {
            Event::Text(piece) => text.push_str(&piece),
            Event::Reasoning(piece) => reasoning.push_str(&piece.text),
            Event::Completed(answer) => done = Some(answer),
            _ => {}
        }
    }

    let done = done.expect("the stream ends with the completion");
    let kept: String = done.reasoning.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(done.text, text);
    assert_eq!(kept, reasoning);
    assert!(said(&done, "three"), "{:?}", done.text);
    assert!(!done.text.contains("<think>"));
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn an_output_limit_is_reported() {
    // The lowest limit the Responses API takes.
    let request = request()
        .max_tokens(16)
        .user("Write a long essay about rivers.");
    let answer = client().complete(&request).await.unwrap();

    assert_eq!(answer.finish, FinishReason::Length);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_conversation_keeps_its_history() {
    let client = client();
    let first = request().user("The code word is 'osprey'. Reply with: noted");
    let noted = client.complete(&first).await.unwrap();

    // Reasoning goes back under the field it came in: the server has to take it.
    let second = first
        .assistant(noted)
        .send_reasoning(true)
        .user("What is the code word? Reply with the word alone.");
    let answer = client.complete(&second).await.unwrap();

    assert!(said(&answer, "osprey"), "{:?}", answer.text);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_system_message_is_taken_or_refused() {
    let client = client();
    let plain = request().user("Name a river of Russia.");
    let instructed = plain
        .clone()
        .message(Message::system("Name one that flows into the White Sea."));

    let without = client.complete(plain).await.unwrap();

    // Sent where it stands (D72): the server takes it there, or rejects it, as a chat template
    // that wants it first does. A model may miss an instruction; the prompt's length tells.
    match client.complete(instructed).await {
        Ok(with) => {
            let input = |answer: &Completion| answer.usage.unwrap().input;
            assert!(input(&with) > input(&without), "{:?}", with.usage);
        }
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{error:?}");
            assert_eq!(error.status(), Some(400));
        }
    }
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_cached_prompt_is_read_back() {
    // The other APIs cache as they see fit, and are not asked.
    if !messages() {
        return;
    }

    // Longer than the least any model caches, 4096 tokens.
    let rules = "The river flows from the lake to the sea. ".repeat(600);
    let request = request()
        .system(rules)
        .cache_system(Cache::Short)
        .user("Where does the river flow? Answer in one sentence.");

    let client = client();
    client.complete(&request).await.unwrap();
    let again = client.complete(&request).await.unwrap();

    let read = again.usage.and_then(|usage| usage.cache_read);
    assert!(read.is_some_and(|tokens| tokens > 0), "{:?}", again.usage);
}

#[derive(Deserialize)]
struct Locker {
    number: u32,
}

fn open_locker() -> Tool {
    Tool::new("open_locker", "Open a locker and say what is in it.").schema(json!({
        "type": "object",
        "properties": {"number": {"type": "integer"}},
        "required": ["number"],
        "additionalProperties": false
    }))
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn tool_results_reach_the_answer() {
    let client = client();
    let tools = Tools::new().add_tool(open_locker(), |args: Locker| async move {
        match args.number {
            7 => Ok("a brass key stamped 4417".to_owned()),
            other => Err(format!("locker {other} is empty")),
        }
    });

    let mut request = request()
        .tools(&tools)
        .user("Open locker 7 and tell me the number stamped on what is inside.");
    let mut called = 0;
    let mut tokens = 0;
    let answer = loop {
        let done = client.complete(&request).await.unwrap();
        tokens += done.usage.map_or(0, |usage| usage.output);
        if done.calls.is_empty() {
            break done;
        }

        assert_eq!(done.finish, FinishReason::ToolCalls);
        called += done.calls.len();
        assert!(called <= 4, "the model keeps calling tools");

        let results = tools.call_all(&done.calls).await;
        request = request.assistant(done).tool_results(results);
    };

    assert!(called >= 1, "the model answered without the tool");
    assert!(said(&answer, "4417"), "{:?}", answer.text);
    assert!(tokens > 0);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_tool_required_by_name_is_called_or_refused() {
    let request = request()
        .tool(open_locker())
        .tool_choice(ToolChoice::tool("open_locker"))
        .user("Say hello.");

    // Never dropped (D40): the server keeps to the choice, or rejects it, as LM Studio does.
    match client().complete(request).await {
        Ok(answer) => {
            assert_eq!(answer.finish, FinishReason::ToolCalls);
            assert_eq!(answer.calls[0].name, "open_locker", "{:?}", answer.calls);
        }
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{error:?}");
            assert_eq!(error.status(), Some(400));
        }
    }
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_strict_tool_is_called_with_arguments_that_fit() {
    let request = request()
        .tool(open_locker().strict(true))
        .user("Open locker 7.");
    let answer = client().complete(request).await.unwrap();

    assert_eq!(answer.finish, FinishReason::ToolCalls);
    assert_eq!(answer.calls[0].parse::<Locker>().unwrap().number, 7);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_forbidden_tool_is_not_called() {
    let request = request()
        .tool(open_locker())
        .tool_choice(ToolChoice::None)
        .user("Open locker 7.");
    let answer = client().complete(request).await.unwrap();

    assert_eq!(answer.finish, FinishReason::Stop);
    assert!(answer.calls.is_empty(), "{:?}", answer.calls);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn an_answer_in_a_schema_parses() {
    #[derive(Deserialize)]
    struct Contents {
        locker: u32,
        item: String,
    }

    let schema = Schema::new(
        "contents",
        json!({
            "type": "object",
            "properties": {"locker": {"type": "integer"}, "item": {"type": "string"}},
            "required": ["locker", "item"],
            "additionalProperties": false
        }),
    );
    // With reasoning on, LM Studio holds the reasoning to the schema too, and sends the JSON as
    // reasoning with no text (wire-protocol 2.6).
    let request = request()
        .reasoning(Effort::Off)
        .response_format(schema.strict(true))
        .user("Locker 7 holds a brass key. Report what is in which locker.");
    let answer = client().complete(request).await.unwrap();

    let contents: Contents = answer.parse().unwrap();
    assert_eq!(contents.locker, 7);
    assert!(
        contents.item.to_lowercase().contains("key"),
        "{:?}",
        contents.item
    );
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn an_image_read_from_disk_is_seen() {
    let message = Message::user("What color is the shape, and what shape is it? Two words.")
        .with(Image::path(IMAGE));
    let answer = client().complete(request().message(message)).await.unwrap();

    assert!(said(&answer, "red"), "{:?}", answer.text);
    assert!(said(&answer, "circle"), "{:?}", answer.text);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_text_file_is_read() {
    let message = Message::user("What is the berth number in the attached file?").with(
        TextFile::text("harbor.txt", "Berth 23 is reserved for the \"Onega\".\n"),
    );
    let answer = client().complete(request().message(message)).await.unwrap();

    assert!(said(&answer, "23"), "{:?}", answer.text);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn the_model_is_listed() {
    let models = client().list_models().await.unwrap();
    let wanted = request().model;

    assert!(models.iter().any(|model| model.id == wanted), "{models:?}");
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_dropped_stream_leaves_the_client_usable() {
    let client = client();
    let long = request().user("Write a very long essay about rivers.");

    let mut stream = client.stream(&long).await.unwrap();
    stream.next().await.unwrap().unwrap();
    drop(stream);

    let answer = client
        .complete(request().user("Reply with the single word: heron"))
        .await
        .unwrap();
    assert!(said(&answer, "heron"), "{:?}", answer.text);
}

#[tokio::test]
#[ignore = "needs a model server"]
async fn a_deadline_that_cannot_be_met_is_a_timeout() {
    let client = builder()
        .layer(Timeout::total(Duration::from_millis(300)))
        .build()
        .unwrap();
    let error = client
        .complete(request().user("Write a very long essay about rivers."))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Timeout);
}
