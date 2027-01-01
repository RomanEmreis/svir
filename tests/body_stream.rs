//! The request body read from files larger than a block, at the default block size, and from
//! files that disagree with the body built for them, read alone or sent by the client.

#![cfg(feature = "client")]
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use serde_json::Value;
use svir::openai::chat::Encoder;
use svir::{Error, ErrorKind, Image, Message, Request, TextFile};

const BLOCK: usize = 48 * 1024;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("svir-body-stream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn pattern(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i * 31 % 251) as u8).collect()
}

async fn read(request: &Request) -> Result<(u64, Vec<u8>), ErrorKind> {
    let body = Encoder::new()
        .encode_files(request)
        .await
        .map_err(|e| e.kind())?;
    let length = body.len();
    let mut stream = body.into_stream();
    let mut out = Vec::new();
    while let Some(block) = stream.next().await {
        out.extend_from_slice(&block.map_err(|e| e.kind())?);
    }
    Ok((length, out))
}

#[tokio::test]
async fn images_around_the_block_size_arrive_whole() {
    for size in [BLOCK - 1, BLOCK, BLOCK + 1, 2 * BLOCK, 5 * BLOCK + 2] {
        let path = scratch(&format!("image-{size}.png"));
        let bytes = pattern(size);
        std::fs::write(&path, &bytes).unwrap();

        let request = Request::new("m").message(Message::user("").with(Image::path(&path)));
        let (length, body) = read(&request).await.unwrap();
        assert_eq!(body.len() as u64, length, "size {size}");

        let body: Value = serde_json::from_slice(&body).unwrap();
        let url = body["messages"][0]["content"][0]["image_url"]["url"]
            .as_str()
            .unwrap();
        let data = url.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(STANDARD.decode(data).unwrap(), bytes, "size {size}");
    }
}

#[tokio::test]
async fn a_text_file_longer_than_a_block_arrives_whole() {
    let text: String = (0..3 * BLOCK)
        .map(|i| ['a', '"', '\\', '\n', '\u{e9}', '\u{20ac}'][i % 6])
        .collect();
    let path = scratch("long.txt");
    std::fs::write(&path, &text).unwrap();

    let request = Request::new("m").message(Message::user("").with(TextFile::path(&path)));
    let (length, body) = read(&request).await.unwrap();
    assert_eq!(body.len() as u64, length);

    let body: Value = serde_json::from_slice(&body).unwrap();
    let content = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(
        content,
        format!("<file name=\"long.txt\">\n{text}\n</file>")
    );
}

#[tokio::test]
async fn a_file_that_grows_by_whole_blocks_is_caught_at_the_end() {
    // Exactly one block when measured, two when read: every block read is full, so only the
    // read past the recorded size can tell.
    let path = scratch("grows.png");
    std::fs::write(&path, pattern(BLOCK)).unwrap();
    let request = Request::new("m").message(Message::user("").with(Image::path(&path)));
    let body = Encoder::new().encode_files(&request).await.unwrap();

    std::fs::write(&path, pattern(2 * BLOCK)).unwrap();
    let mut stream = body.into_stream();
    let mut failure = None;
    while let Some(block) = stream.next().await {
        if let Err(error) = block {
            failure = Some(error.kind());
        }
    }
    assert_eq!(failure, Some(ErrorKind::Attachment));
}

#[tokio::test]
async fn a_file_that_is_gone_fails_the_stream() {
    let path = scratch("gone.png");
    std::fs::write(&path, pattern(10)).unwrap();
    let request = Request::new("m").message(Message::user("").with(Image::path(&path)));
    let body = Encoder::new().encode_files(&request).await.unwrap();

    std::fs::remove_file(&path).unwrap();
    let blocks: Vec<_> = body.into_stream().collect().await;
    let error = blocks.last().unwrap().as_ref().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Attachment);
    assert_eq!(error.detail(), Some("the file could not be read"));
    assert_eq!(error.part(), Some((0, 0)));
}

/// The error the body of `request` ends with when `change` runs between building and sending it.
async fn failure(request: &Request, change: impl FnOnce()) -> Error {
    let body = Encoder::new().encode_files(request).await.unwrap();
    change();

    let mut stream = body.into_stream();
    while let Some(block) = stream.next().await {
        if let Err(error) = block {
            return error;
        }
    }
    panic!("the body streamed whole");
}

#[tokio::test]
async fn the_detail_says_how_a_file_disagrees_with_its_body() {
    let path = scratch("disagrees.txt");
    let write = |text: &str| std::fs::write(&path, text).unwrap();
    let measured = Request::new("m").message(Message::user("Read:").with(TextFile::path(&path)));
    let declared = Request::new("m")
        .message(Message::user("Read:").with(TextFile::path(&path).escaped_len(5)));

    write("abc");
    let error = failure(&measured, || write("abcd")).await;
    assert_eq!(
        error.to_string(),
        "an attachment could not be sent: the file changed size after the body was built"
    );

    // The same size, but a quote to escape: svir measured the file, so it changed.
    write("abc");
    let error = failure(&measured, || write("a\"c")).await;
    assert_eq!(
        error.detail(),
        Some("the file changed after the body was built")
    );

    // The file is as it was, and the length the caller declared is not its own.
    write("abc");
    let error = failure(&declared, || {}).await;
    assert_eq!(
        error.detail(),
        Some("a text file is not the escaped length it declares")
    );

    // With a declared length, a change of size is still told as one.
    let error = failure(&declared, || write("abcd")).await;
    assert_eq!(
        error.detail(),
        Some("the file changed size after the body was built")
    );
    assert_eq!(error.part(), Some((0, 1)));
}

#[cfg(feature = "testing")]
#[tokio::test]
async fn the_client_keeps_the_part_of_an_attachment_that_fails_as_it_is_sent() {
    use svir::Client;
    use svir::testing::{Answer, MockServer, Reply};

    // A length the size allows: the body is built and sent, and fails once the file is read.
    let path = scratch("sent.txt");
    std::fs::write(&path, "abc").unwrap();
    let request = Request::new("m")
        .message(Message::user("Read:").with(TextFile::path(&path).escaped_len(5)));

    let server = MockServer::start([Reply::openai(&Answer::new().text("unused"))])
        .await
        .unwrap();
    let client = Client::openai(server.url()).build().unwrap();

    let error = client.complete(&request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Attachment);
    assert_eq!(
        error.detail(),
        Some("a text file is not the escaped length it declares")
    );
    assert_eq!(error.part(), Some((0, 1)));
}

#[tokio::test]
async fn only_a_regular_file_is_an_attachment() {
    let directory = scratch("directory");
    std::fs::create_dir_all(&directory).unwrap();
    let mut paths = vec![directory];
    // One that never ends: reading it to its end would not either.
    if cfg!(unix) {
        paths.push("/dev/zero".into());
    }

    for path in paths {
        let text = Message::user("Read:").with(TextFile::path(&path));
        let image = Message::user("Look:").with(Image::path(&path).media_type("image/png"));

        for message in [text, image] {
            let request = Request::new("m").message(message);
            let error = Encoder::new().encode_files(&request).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Attachment);
            assert_eq!(
                error.detail(),
                Some("the path is not that of a regular file")
            );
            assert_eq!(error.part(), Some((0, 1)));
        }
    }
}

#[cfg(feature = "testing")]
#[tokio::test]
async fn a_client_told_not_to_reads_no_file() {
    use svir::testing::{Answer, Reply, Scripted};
    use svir::{Client, Limits};

    let path = scratch("private.txt");
    std::fs::write(&path, "not for the model").unwrap();
    let in_json = serde_json::json!({
        "role": "user",
        "parts": [{"text": "hi"}, {"file": {"name": "notes", "path": path}}],
    });
    let from_elsewhere: Message = serde_json::from_value(in_json).unwrap();
    let in_memory = Message::user("hi").with(TextFile::text("notes", "for the model"));

    for (name, client) in [
        ("chat", Client::openai("http://127.0.0.1:1")),
        ("responses", Client::openai_responses("http://127.0.0.1:1")),
        (
            "messages",
            Client::anthropic().base_url("http://127.0.0.1:1"),
        ),
    ] {
        let answer = Answer::new().text("ok");
        let backend = Scripted::new([match name {
            "chat" => Reply::openai(&answer),
            "responses" => Reply::openai_responses(&answer),
            _ => Reply::anthropic(&answer),
        }]);
        let client = client
            .attachment_paths(false)
            .limits(Limits::default())
            .http(backend.clone())
            .build()
            .unwrap();
        let request = |message: &Message| {
            Request::new("m")
                .max_tokens(16)
                .user("first")
                .message(message.clone())
        };

        let error = client.complete(request(&from_elsewhere)).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Attachment, "{name}");
        assert_eq!(error.detail(), Some("the client does not read file paths"));
        assert_eq!(error.part(), Some((1, 1)));
        assert!(backend.requests().is_empty(), "{name}");

        let done = client.complete(request(&in_memory)).await.unwrap();
        assert_eq!(done.text, "ok", "{name}");
    }
}
