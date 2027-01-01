//! The limits of a model listing, which passes through no layer and has to end on its own.

#![allow(clippy::unwrap_used)]

use svir::testing::{Reply, Scripted};
use svir::{Client, ErrorKind, Limits};

/// A page of the Messages API's listing with one model, and more after `last`.
fn page(last: &str) -> String {
    format!(r#"{{"data":[{{"id":"m-{last}"}}],"has_more":true,"last_id":"{last}"}}"#)
}

fn json(body: impl Into<String>) -> Reply {
    Reply::status(200).json(body.into())
}

fn openai(backend: &Scripted, limits: Limits) -> Client<Scripted> {
    Client::openai("http://127.0.0.1:1")
        .limits(limits)
        .http(backend.clone())
        .build()
        .unwrap()
}

fn anthropic(backend: &Scripted, limits: Limits) -> Client<Scripted> {
    Client::anthropic()
        .base_url("http://127.0.0.1:1")
        .limits(limits)
        .http(backend.clone())
        .build()
        .unwrap()
}

#[tokio::test]
async fn a_cursor_that_goes_round_is_not_followed_for_good() {
    let backend = Scripted::new((0..500).map(|n| json(page(if n % 2 == 0 { "a" } else { "b" }))));
    let client = anthropic(&backend, Limits::default());

    let error = client.list_models().await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResponseLimit);
    assert_eq!(backend.requests().len(), 100);
}

#[tokio::test]
async fn a_listing_is_held_to_its_bytes() {
    let listing = r#"{"data":[{"id":"a"}]}"#;
    let limits = Limits::default().wire_bytes(listing.len());

    let backend = Scripted::new([json(listing), json(format!("{listing} "))]);
    let client = openai(&backend, limits);
    assert_eq!(client.list_models().await.unwrap()[0].id, "a");
    let error = client.list_models().await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResponseLimit);

    // The limit on an answer is far above what a listing may take.
    let padding = " ".repeat(8 * 1024 * 1024);
    let backend = Scripted::new([json(format!("{listing}{padding}"))]);
    let client = openai(&backend, Limits::default());
    let error = client.list_models().await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResponseLimit);
}

#[tokio::test]
async fn the_pages_share_the_bytes() {
    let last = r#"{"data":[{"id":"z"}],"has_more":false}"#;
    let whole = page("a").len() + last.len();

    for (limit, fits) in [(whole, true), (whole - 1, false)] {
        let backend = Scripted::new([json(page("a")), json(last)]);
        let client = anthropic(&backend, Limits::default().wire_bytes(limit));

        let listed = client.list_models().await;
        match listed {
            Ok(models) => assert!(fits && models.len() == 2),
            Err(error) => assert!(!fits && error.kind() == ErrorKind::ResponseLimit),
        }
    }
}
