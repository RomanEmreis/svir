//! Runs the encoder cases of the conformance suite: `tests/conformance/encoder/*.json` for Chat
//! Completions, `tests/conformance/responses/encoder/*.json` for Responses, and
//! `tests/conformance/anthropic/encoder/*.json` for Messages, in the format described in
//! `tests/conformance/README.md`.

#![cfg(feature = "client")]
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::Attachments;
use futures_util::StreamExt;
use serde_json::{Value, json};
use svir::body::Body;
use svir::{Error, ErrorKind, Request, anthropic, openai};

/// An encoder of one wire API, as the runner drives it.
trait Encode: Sized {
    fn build(options: &Value) -> Self;
    fn block_bytes(self, bytes: usize) -> Self;
    fn encode(&self, request: &Request) -> Result<Body, Error>;
    async fn encode_files(&self, request: &Request) -> Result<Body, Error>;
}

impl Encode for openai::chat::Encoder {
    fn build(options: &Value) -> Self {
        let mut encoder = Self::new().lean(options["lean"].as_bool().unwrap_or(false));
        if let Some(tokens) = options["context_tokens"].as_u64() {
            encoder = encoder.context_tokens(tokens);
        }
        if let Some(tokens) = options["image_tokens"].as_u64() {
            encoder = encoder.image_tokens(tokens);
        }
        encoder
    }

    fn block_bytes(self, bytes: usize) -> Self {
        Self::block_bytes(self, bytes)
    }

    fn encode(&self, request: &Request) -> Result<Body, Error> {
        Self::encode(self, request)
    }

    async fn encode_files(&self, request: &Request) -> Result<Body, Error> {
        Self::encode_files(self, request).await
    }
}

impl Encode for openai::responses::Encoder {
    fn build(options: &Value) -> Self {
        let mut encoder = Self::new();
        if let Some(tokens) = options["context_tokens"].as_u64() {
            encoder = encoder.context_tokens(tokens);
        }
        if let Some(tokens) = options["image_tokens"].as_u64() {
            encoder = encoder.image_tokens(tokens);
        }
        encoder
    }

    fn block_bytes(self, bytes: usize) -> Self {
        Self::block_bytes(self, bytes)
    }

    fn encode(&self, request: &Request) -> Result<Body, Error> {
        Self::encode(self, request)
    }

    async fn encode_files(&self, request: &Request) -> Result<Body, Error> {
        Self::encode_files(self, request).await
    }
}

impl Encode for anthropic::messages::Encoder {
    fn build(options: &Value) -> Self {
        let mut encoder = Self::new();
        if let Some(tokens) = options["context_tokens"].as_u64() {
            encoder = encoder.context_tokens(tokens);
        }
        if let Some(tokens) = options["image_tokens"].as_u64() {
            encoder = encoder.image_tokens(tokens);
        }
        encoder
    }

    fn block_bytes(self, bytes: usize) -> Self {
        Self::block_bytes(self, bytes)
    }

    fn encode(&self, request: &Request) -> Result<Body, Error> {
        Self::encode(self, request)
    }

    async fn encode_files(&self, request: &Request) -> Result<Body, Error> {
        Self::encode_files(self, request).await
    }
}

fn request(case: &Value, place: &Attachments<'_>) -> Request {
    let send_reasoning = case["options"]["send_reasoning"].as_bool();
    common::request(
        &case["request"],
        send_reasoning,
        &case["attachments"],
        place,
    )
}

fn encoder<E: Encode>(case: &Value, block: Option<usize>) -> E {
    let encoder = E::build(&case["options"]);
    match block {
        Some(bytes) => encoder.block_bytes(bytes),
        None => encoder,
    }
}

/// Writes the attachments as files. One with a `declared_size` is written at that size, so the
/// body is built against it; `change` then writes what the case says the file holds.
fn write(case: &Value, dir: &Path, change: bool) {
    std::fs::create_dir_all(dir).unwrap();
    for (key, attachment) in case["attachments"].as_object().into_iter().flatten() {
        let real = common::content(attachment);
        let bytes = match attachment["declared_size"].as_u64() {
            Some(size) if !change => vec![b'x'; size as usize],
            _ => real,
        };
        std::fs::write(dir.join(key), bytes).unwrap();
    }
}

/// What a case checks of an error: its kind, and the part it names.
type Failure = (ErrorKind, Option<(usize, usize)>);

fn failure(error: Error) -> Failure {
    (error.kind(), error.part())
}

async fn collect(body: Body) -> Result<Vec<u8>, Failure> {
    let mut stream = std::pin::pin!(body.into_stream());
    let mut out = Vec::new();
    while let Some(block) = stream.next().await {
        out.extend_from_slice(&block.map_err(failure)?);
    }
    Ok(out)
}

/// Differences between the expectation and what encoding produced, empty when they agree.
fn compare(expect: &Value, got: &Result<(u64, Vec<u8>), Failure>) -> Vec<String> {
    let mut diffs = Vec::new();
    match (expect.get("body"), got) {
        (Some(want), Ok((length, bytes))) => {
            if *length != bytes.len() as u64 {
                diffs.push(format!("streamed {} bytes, declared {length}", bytes.len()));
            }
            match serde_json::from_slice::<Value>(bytes) {
                Ok(body) if body == *want => {}
                Ok(body) => diffs.push(format!("body {body} != {want}")),
                Err(error) => diffs.push(format!("not JSON: {error}")),
            }
        }
        (Some(_), Err((kind, _))) => diffs.push(format!("error {kind:?}, expected a body")),
        (None, Ok(_)) => diffs.push(format!("a body, expected error {}", expect["error"])),
        (None, Err((kind, part))) => {
            if serde_json::to_value(kind).unwrap() != expect["error"] {
                diffs.push(format!("error {kind:?} != {}", expect["error"]));
            }
            let part = part.map(|(message, part)| json!([message, part]));
            if part.as_ref() != expect.get("part") {
                diffs.push(format!("part {part:?} != {:?}", expect.get("part")));
            }
        }
    }
    diffs
}

#[tokio::test]
async fn encoder_conformance() {
    conformance::<openai::chat::Encoder>("encoder", 40).await;
}

#[tokio::test]
async fn responses_encoder_conformance() {
    conformance::<openai::responses::Encoder>("responses/encoder", 25).await;
}

#[tokio::test]
async fn messages_encoder_conformance() {
    conformance::<anthropic::messages::Encoder>("anthropic/encoder", 30).await;
}

/// Runs the cases of `directory`, which must make more than `least` runs.
async fn conformance<E: Encode>(directory: &str, least: usize) {
    let (_, cases) = common::cases(directory);
    let scratch = std::env::temp_dir().join(format!(
        "svir-conformance-{}-{}",
        directory.replace('/', "-"),
        std::process::id()
    ));
    let (mut failures, mut pending, mut runs) = (Vec::new(), Vec::new(), 0);

    for (name, case) in &cases {
        let expect = &case["expect"];
        if let Some(open) = expect.get("open") {
            pending.push(format!("{name}: open {open}"));
            continue;
        }
        let open = case.get("open").is_some();
        let mut report = |label: &str, diffs: Vec<String>| {
            for diff in diffs {
                let line = format!("{name} {label}: {diff}");
                if open {
                    pending.push(line)
                } else {
                    failures.push(line)
                }
            }
        };

        // From files, once per block size and once with the default.
        let dir = scratch.join(name);
        let mut blocks: Vec<Option<usize>> = case["options"]["block_bytes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| Some(v.as_u64().unwrap() as usize))
            .collect();
        blocks.push(None);
        for block in blocks {
            runs += 1;
            let label = format!("files/{block:?}");
            let encoder = encoder::<E>(case, block);
            let request = request(case, &Attachments::Files(&dir));

            write(case, &dir, false);
            let built = encoder.encode_files(&request).await;
            write(case, &dir, true);
            let got = match built {
                Ok(body) => {
                    let length = body.len();
                    let again = body.clone();
                    let first = collect(body).await;
                    if let Ok(bytes) = &first {
                        if collect(again).await.as_ref() != Ok(bytes) {
                            report(&label, vec!["a clone produced different bytes".into()]);
                        }
                    }
                    first.map(|bytes| (length, bytes))
                }
                Err(error) => Err(failure(error)),
            };
            report(&label, compare(expect, &got));
        }

        // From memory, without I/O, when no attachment is said to change on disk.
        let changes = case["attachments"]
            .as_object()
            .is_some_and(|all| all.values().any(|a| a.get("declared_size").is_some()));
        if !changes {
            runs += 1;
            let request = request(case, &Attachments::Memory);
            let got = match encoder::<E>(case, None).encode(&request) {
                Ok(body) => {
                    let length = body.len();
                    body.into_bytes()
                        .map(|bytes| (length, bytes.to_vec()))
                        .map_err(failure)
                }
                Err(error) => Err(failure(error)),
            };
            report("memory", compare(expect, &got));
        }
    }

    let _ = std::fs::remove_dir_all(&scratch);
    for line in &pending {
        eprintln!("pending: {line}");
    }
    assert!(runs > least, "only {runs} runs");
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
