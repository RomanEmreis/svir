//! Runs the transport cases of the conformance suite: `tests/conformance/transport/*.json` for
//! Chat Completions, `tests/conformance/responses/transport/*.json` for Responses, and
//! `tests/conformance/anthropic/transport/*.json` for Messages, in the format described in
//! `tests/conformance/README.md`, against `svir::testing::MockServer`.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Attachments, server};
use serde_json::{Value, json};
use svir::{Client, Error, Event, Request};

/// The wire API of a directory of cases.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Api {
    Chat,
    Responses,
    Messages,
}

/// Builds the client a case describes, with the usage default off: the suite's notation sends a
/// field only when the request sets it.
fn client(api: Api, config: &Value, base_url: &str) -> Result<Client, Error> {
    let builder = match api {
        Api::Chat => Client::openai(base_url),
        Api::Responses => Client::openai_responses(base_url),
        Api::Messages => Client::anthropic().base_url(base_url),
    };
    let mut builder = builder.include_usage(false);
    if let Some(key) = config["api_key"].as_str() {
        builder = builder.api_key(key);
    }
    for (name, value) in config["headers"].as_object().into_iter().flatten() {
        builder = builder.header(name, value.as_str().unwrap());
    }
    if let Some(ms) = config["timeout_ms"].as_u64() {
        builder = builder.idle_timeout(Duration::from_millis(ms));
    }
    if config["allow_http"].as_bool() == Some(true) {
        builder = builder.allow_http();
    }
    if let Some(retry) = config["lean_retry"].as_bool() {
        builder = builder.lean_retry(retry);
    }
    builder.build()
}

fn failed(error: &Error, text: &str, reasoning: &str) -> Value {
    json!({
        "error": serde_json::to_value(error.kind()).unwrap(),
        "retryable": error.is_retryable(),
        "retry_after_ms": error.retry_after().map(|delay| delay.as_millis() as u64),
        "status": error.status(),
        "request_id": error.request_id(),
        "message": error.server_message(),
        "partial": {"text": text, "reasoning": reasoning},
    })
}

/// Makes one call and returns what happened, in the suite's outcome notation, with every error
/// seen on the way.
async fn call(api: Api, client: &Client, call: &Value, errors: &mut Vec<String>) -> Value {
    let mut note = |error: &Error| errors.push(format!("{error} {error:?}"));

    if call.get("list_models").is_some() {
        return match client.list_models().await {
            Ok(models) => json!({"models": models}),
            Err(error) => {
                note(&error);
                failed(&error, "", "")
            }
        };
    }

    let request = match call.get("request") {
        Some(notation) => common::request(notation, None, &Value::Null, &Attachments::Memory),
        None => default_request(api),
    };

    let (mut text, mut reasoning) = (String::new(), String::new());
    let mut stream = match client.stream(&request).await {
        Ok(stream) => stream,
        Err(error) => {
            note(&error);
            return failed(&error, &text, &reasoning);
        }
    };

    let read_all = [json!("read_all")];
    let actions = call
        .get("client")
        .and_then(Value::as_array)
        .map_or(&read_all[..], Vec::as_slice);

    for action in actions {
        if action == "cancel" {
            drop(stream);
            return json!({"cancelled": true, "partial": {"text": text, "reasoning": reasoning}});
        }

        let events = action
            .get("read_events")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX);

        let deadline = action
            .get("read_for_ms")
            .and_then(Value::as_u64)
            .map(|ms| Instant::now() + Duration::from_millis(ms));

        for _ in 0..events {
            let next = match deadline {
                None => stream.next().await,
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match tokio::time::timeout(left, stream.next()).await {
                        Ok(next) => next,
                        Err(_) => break,
                    }
                }
            };

            match next {
                Some(Ok(Event::Text(delta))) => text.push_str(&delta),
                Some(Ok(Event::Reasoning(delta))) => reasoning.push_str(&delta.text),
                Some(Ok(Event::Completed(done))) => {
                    let mut completion = serde_json::to_value(&done).unwrap();
                    completion.as_object_mut().unwrap().remove("timing");
                    return json!({"completion": completion});
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => {
                    note(&error);
                    return failed(&error, &text, &reasoning);
                }
                None => return json!({"ended": true}),
            }
        }
    }

    json!({"pending": true, "partial": {"text": text, "reasoning": reasoning}})
}

/// The request a call makes when it gives none: the Messages API needs `max_tokens`.
fn default_request(api: Api) -> Request {
    match api {
        Api::Chat | Api::Responses => common::default_request(),
        Api::Messages => common::default_request().max_tokens(16),
    }
}

/// Differences between an expected outcome and what a call produced.
fn compare(expected: &Value, got: &Value, elapsed: Duration) -> Vec<String> {
    let mut diffs = Vec::new();
    if let Some(limit) = expected.get("within_ms").and_then(Value::as_u64) {
        if elapsed > Duration::from_millis(limit) {
            diffs.push(format!("took {} ms, limit {limit}", elapsed.as_millis()));
        }
    }

    if let Some(want) = expected.get("completion") {
        let mut want = want.clone();
        want.as_object_mut()
            .unwrap()
            .entry("text")
            .or_insert(json!(""));

        if got.get("completion") != Some(&want) {
            diffs.push(format!("{got} != completion {want}"));
        }
    } else if let Some(kind) = expected.get("error") {
        if got.get("error") != Some(kind) {
            diffs.push(format!("{got} != error {kind}"));
            return diffs;
        }

        for field in [
            "retryable",
            "retry_after_ms",
            "status",
            "request_id",
            "message",
        ] {
            if let Some(want) = expected.get(field) {
                if &got[field] != want {
                    diffs.push(format!("{field} {} != {want}", got[field]));
                }
            }
        }
    } else if expected.get("cancelled").is_some() {
        if got.get("cancelled").is_none() {
            diffs.push(format!("{got} != cancelled"));
        }
    } else if let Some(models) = expected.get("models") {
        if got.get("models") != Some(models) {
            diffs.push(format!("{got} != models {models}"));
        }
    } else {
        diffs.push(format!("unknown expectation {expected}"));
    }

    for field in ["text", "reasoning"] {
        if let Some(want) = expected.pointer(&format!("/partial/{field}")) {
            let have = got
                .pointer(&format!("/partial/{field}"))
                .unwrap_or(&Value::Null);
            if have != want {
                diffs.push(format!("partial {field} {have} != {want}"));
            }
        }
    }

    diffs
}

async fn run(api: Api, dir: &Path, case: &Value) -> Vec<String> {
    let config = &case["config"];
    let urls: Vec<&str> = match &config["base_url"] {
        Value::Array(list) => list.iter().map(|url| url.as_str().unwrap()).collect(),
        url => vec![url.as_str().unwrap()],
    };

    // What must never be shown: the API key, and the values of the caller's headers.
    let secrets: Vec<&str> = config["api_key"]
        .as_str()
        .into_iter()
        .chain(
            config["headers"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(_, value)| value.as_str().unwrap()),
        )
        .collect();
    let mut diffs = Vec::new();

    if let Some(want) = case.get("expect_config") {
        for url in urls {
            // Without a TLS feature the built-in transport refuses an https URL, whatever the
            // case expects.
            if url.starts_with("https:") && !cfg!(any(feature = "tls-ring", feature = "tls-aws-lc"))
            {
                continue;
            }
            let got = match client(api, config, url) {
                Ok(_) => "accepted",
                Err(_) => "rejected",
            };
            if want.as_str() != Some(got) {
                diffs.push(format!("{url}: {got} != {want}"));
            }
        }
        return diffs;
    }

    let (script, ids) = named(api, case["server"].as_array().unwrap());
    for url in urls {
        let server = server::start(dir, &script).await;
        let client = match client(api, config, &url.replace("{server}", server.url())) {
            Ok(client) => client,
            Err(error) => {
                diffs.push(format!("{url}: the client was not built: {error}"));
                continue;
            }
        };

        let mut shown = vec![format!("{client:?}")];
        for step in case["calls"].as_array().unwrap() {
            let expected = &step["expect"];
            let started = Instant::now();
            let sent = server.requests().len();
            let mut got = call(api, &client, step, &mut shown).await;
            let answered = &ids[sent.min(ids.len())..server.requests().len().min(ids.len())];
            diffs.extend(names_its_response(&mut got, answered));
            // An open expectation still makes its call; only the outcome is not compared.
            if expected.get("open").is_none() {
                diffs.extend(compare(expected, &got, started.elapsed()));
            }
        }

        if case.get("expect_closed").is_some()
            && !server.closed_within(Duration::from_secs(1)).await
        {
            diffs.push("the connection was not closed".into());
        }

        diffs.extend(server::check_requests(
            &case["expect_requests"],
            &server.requests(),
        ));

        for secret in &secrets {
            if shown.iter().any(|text| text.contains(secret)) {
                diffs.push(format!("{secret} shows in Debug or Display output"));
            }
        }
    }
    diffs
}

/// The replies of a case, each that answers with a status and names no response of its own
/// given a request ID, and those IDs, one entry per reply: `None` for a reply the case names
/// itself or that never answers.
fn named(api: Api, replies: &[Value]) -> (Vec<Value>, Vec<Option<String>>) {
    let header = match api {
        Api::Messages => "request-id",
        Api::Chat | Api::Responses => "x-request-id",
    };

    replies
        .iter()
        .enumerate()
        .map(|(index, reply)| {
            let headers = reply["headers"].as_object();
            let own = headers.is_some_and(|headers| {
                headers.contains_key("request-id") || headers.contains_key("x-request-id")
            });
            if reply.get("status").is_none() || own {
                return (reply.clone(), None);
            }

            let id = format!("req_suite_{index}");
            let mut reply = reply.clone();
            reply["headers"][header] = json!(id);
            (reply, Some(id))
        })
        .unzip()
}

/// Whether an outcome names the response it came with: every completion, and every error after
/// a response arrived, carries the ID of a reply its call was answered with (D65). `answered` is
/// the IDs the suite gave those replies; the check holds only when it gave every one. An ID the
/// suite gave is then taken out of a completion, which a case's expectation does not list.
fn names_its_response(got: &mut Value, answered: &[Option<String>]) -> Vec<String> {
    let ids: Vec<&str> = answered.iter().flatten().map(String::as_str).collect();
    if ids.is_empty() || ids.len() != answered.len() {
        return Vec::new();
    }

    let mut diffs = Vec::new();
    if let Some(done) = got.get_mut("completion").and_then(Value::as_object_mut) {
        let last = ids[ids.len() - 1];
        match done.remove("request_id") {
            Some(id) if id == last => {}
            other => diffs.push(format!("completion request_id {other:?} != {last}")),
        }
    } else if got.get("error").is_some() {
        let id = got["request_id"].as_str();
        if !id.is_some_and(|id| ids.contains(&id)) {
            diffs.push(format!("error request_id {id:?}, not one of {ids:?}"));
        }
    }

    diffs
}

#[tokio::test]
async fn transport_conformance() {
    conformance(Api::Chat, "transport", 40).await;
}

#[tokio::test]
async fn responses_transport_conformance() {
    conformance(Api::Responses, "responses/transport", 6).await;
}

#[tokio::test]
async fn messages_transport_conformance() {
    conformance(Api::Messages, "anthropic/transport", 8).await;
}

/// Runs the cases of `directory`, of which there must be more than `least`.
async fn conformance(api: Api, directory: &str, least: usize) {
    let (dir, cases) = common::cases(directory);
    let (mut failures, mut pending) = (Vec::new(), Vec::new());

    for (name, case) in &cases {
        let open = case.get("open").is_some();
        let skipped = case["calls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|step| step["expect"].get("open"));
        for decision in skipped {
            pending.push(format!("{name}: open {decision}"));
        }
        for diff in run(api, &dir, case).await {
            let line = format!("{name}: {diff}");
            if open {
                pending.push(line)
            } else {
                failures.push(line)
            }
        }
    }

    for line in &pending {
        eprintln!("pending: {line}");
    }
    assert!(cases.len() > least, "only {} cases", cases.len());
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
