//! What a client leaves out for a model that refuses it, where the transport cases cannot reach:
//! calls that overlap, and the mark on the streams.

#![allow(clippy::unwrap_used)]

use std::time::Duration;

use serde_json::Value;
use svir::prelude::*;
use svir::testing::{Answer, Reply, Scripted};

fn pong() -> Reply {
    Reply::openai(&Answer::new().text("pong"))
}

fn client(backend: &Scripted) -> svir::ClientBuilder<Scripted> {
    Client::openai("http://127.0.0.1:1").http(backend.clone())
}

fn request() -> Request {
    Request::new("m").reasoning(Effort::Max).user("ping")
}

/// Which of the optional fields each request carried: the effort, and asking for usage.
fn sent(backend: &Scripted) -> Vec<(bool, bool)> {
    backend
        .requests()
        .iter()
        .map(|request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            (
                body.get("reasoning_effort").is_some(),
                body.get("stream_options").is_some(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_refusal_a_clone_learned_meanwhile_is_still_retried() {
    let backend = Scripted::new([
        Reply::status(400).wait(Duration::from_millis(20)),
        Reply::status(400).wait(Duration::from_millis(200)),
        pong(),
        pong(),
    ]);
    let first = client(&backend).build().unwrap();
    let second = first.clone();

    // Both are refused, and the first has learned from it before the second hears.
    let (one, two) = tokio::join!(first.complete(request()), second.complete(request()));
    for done in [one.unwrap(), two.unwrap()] {
        assert!(done.left_out.reasoning);
        assert!(!done.left_out.usage);
    }

    assert_eq!(
        sent(&backend),
        [(true, true), (true, true), (false, true), (false, true)]
    );
}

#[tokio::test]
async fn the_streams_say_what_was_left_out() {
    let backend = Scripted::new([Reply::status(400), pong(), pong(), pong()]);
    let client = client(&backend)
        .wrap(|request, next| async move {
            let stream = next.run(request).await?;
            // A layer sees it before the first event.
            assert!(stream.left_out().reasoning);
            Ok(stream)
        })
        .build()
        .unwrap();

    let stream = client.stream(request()).await.unwrap();
    assert!(stream.left_out().reasoning);
    assert!(stream.completion().await.unwrap().left_out.reasoning);

    let raw = client.send(request()).await.unwrap();
    assert!(raw.left_out().reasoning);

    let raw = client.send(Request::new("m").user("ping")).await.unwrap();
    assert!(raw.left_out().is_empty());
}
