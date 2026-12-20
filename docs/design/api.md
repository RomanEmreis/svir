# The API

The API is decided in D13-D19: one `Client` type over every wire API, a `Request` built with
methods, and the answer as a stream of events or whole. This file shows it in use, level by
level, and how the crate is cut into features.

## Four levels

Each level is needed less often than the one before and gives more control.

**Talk to a model.**

```rust
use svir::prelude::*;

let client = Client::openai("http://127.0.0.1:1234").build()?;
let request = Request::new("qwen3-27b")
    .system("Be precise.")
    .reasoning(Effort::Low)
    .user("Explain ownership in one paragraph.");

let answer = client.complete(&request).await?;
println!("{}", answer.text);

let mut stream = client.stream(&request).await?;
while let Some(event) = stream.next().await {
    match event? {
        Event::Text(delta) => print!("{delta}"),
        Event::Reasoning(r) => eprint!("{}", r.text),
        Event::Completed(done) => println!("\n{:?}", done.usage),
        _ => {}
    }
}
```

The same request goes to the Messages API through `Client::anthropic()`, once it sets
`max_tokens`, which that API requires (D53), and to the OpenAI Responses API through
`Client::openai_responses(url)`, with nothing stored on the server (D57, D58):

```rust
let claude = Client::anthropic().api_key_env("ANTHROPIC_API_KEY").build()?;
let answer = claude.complete(request.clone().max_tokens(4096)).await?;

let openai = Client::openai_responses("https://api.openai.com")
    .api_key_env("OPENAI_API_KEY")
    .build()?;
let answer = openai.complete(&request).await?;
```

**Attachments, tools, and composition.** The loop that feeds tool results back is caller code
(D6):

```rust
#[derive(Deserialize, JsonSchema)]
struct Lookup {
    value: i64,
}

let llm = Client::openai("http://127.0.0.1:1234")
    .api_key_env("LMSTUDIO_API_KEY")
    .layer(Retry::connect(3))
    .layer(Timeout::first_token(Duration::from_secs(120)))
    .wrap(|req, next| async move {
        let started = Instant::now();
        let reply = next.run(req).await;
        tracing::info!(elapsed = ?started.elapsed(), "upstream answered");
        reply
    })
    .build()?;

let tools = Tools::new()
    .add("lookup", "Look up a value.", |args: Lookup| async move { (args.value * 2).to_string() });
let msg = Message::user("What changed between these two?")
    .with(Image::path("before.png"))
    .with(Image::path("after.png"))
    .with(TextFile::path("diff.patch"));

let mut request = Request::new("qwen3-27b").tools(&tools).message(msg);
loop {
    let done = llm.complete(&request).await?;
    if done.calls.is_empty() {
        break println!("{}", done.text);
    }
    let results = tools.call_all(&done.calls).await;
    request = request.assistant(done).tool_results(results);
}
```

`reply` in the `wrap` closure arrives with the response headers, not the whole answer; a layer
that needs the whole answer wraps the returned stream (D15).

**Structured output.** An answer as JSON to the schema of a type, read back into it; nothing
checks it on the way in but the parse (D40, D41). `.tool_choice(ToolChoice::tool("lookup"))`
requires a call in the same way:

```rust
#[derive(Deserialize, JsonSchema)]
struct River {
    name: String,
    length_km: u32,
}

let request = Request::new("qwen3-27b")
    .response_format(Schema::of::<River>())
    .user("Describe the river that joins Lake Onega to Lake Ladoga.");
let river: River = llm.complete(&request).await?.parse()?;
```

**A proxy or a custom transport.** Relay the server's bytes unchanged and decode them on the way
past (D20):

```rust
let mut raw = client.send(&request).await?;
let mut decoder = Decoder::lenient().think(Think::Split);
while let Some(bytes) = raw.next().await {
    let bytes = bytes?;
    browser.send(bytes.clone()).await?;
    for event in decoder.push(&bytes) {
        store(event?);
    }
}
decoder.finish()?; // TruncatedStream without [DONE]
```

**Types and the stream only.** An engine with its own provider interface, journal, and budgets
wraps `EventStream` in its own trait: `next_event()` is `stream.next()`, and cancelling is
dropping the stream, which closes the connection. It adds no `Retry` layer, since it accounts
for retries itself (D16). The pull interface belongs to the consumer, not to svir (D4).

## Crates and features

One crate, `svir`, with no procedural macros (D14). Without features: the types and the codecs,
every wire API among them; a wire API becomes a feature only when it brings dependencies (D56).
`client`, on by default, adds `Client`, `EventStream`, the HTTP seam, and the hyper and tokio
transport. HTTPS in that transport is `tls-ring` or `tls-aws-lc`, neither on by default (D34).
The rest is opt-in:
`schemars` for `Tools::add` and `Schema::of`, `tracing` for the `Trace` layer, and `testing` for
`svir::testing` (P22).

The features, and what each enables, are listed in the
[crate documentation](https://docs.rs/svir/latest/svir/#feature-flags).
