//! The loop that feeds tool results back: caller code, a few lines long.

#![allow(clippy::unwrap_used)]

use serde::Deserialize;
use serde_json::{Value, json};
use svir::prelude::*;
use svir::testing::{Answer, Reply, Scripted};

#[derive(Deserialize)]
struct Double {
    value: i64,
}

#[tokio::test]
async fn tool_results_go_back_until_the_model_answers() {
    let model = Scripted::new([
        Reply::openai(&Answer::new().tool_call("call-a", "double", r#"{"value":21}"#)),
        Reply::openai(&Answer::new().text("It is 42.")),
    ]);
    let client = Client::openai("http://127.0.0.1:1")
        .include_usage(false)
        .http(model.clone())
        .build()
        .unwrap();

    let double = Tool::new("double", "Double a value.").schema(json!({
        "type": "object",
        "properties": {"value": {"type": "integer"}},
        "required": ["value"]
    }));
    let tools = Tools::new().add_tool(double, |args: Double| async move {
        (args.value * 2).to_string()
    });

    let mut request = Request::new("m").tools(&tools).user("What is 21 doubled?");
    let answer = loop {
        let done = client.complete(&request).await.unwrap();
        if done.calls.is_empty() {
            break done.text;
        }

        let results = tools.call_all(&done.calls).await;
        request = request.assistant(done).tool_results(results);
    };
    assert_eq!(answer, "It is 42.");

    let bodies: Vec<Value> = model
        .requests()
        .iter()
        .map(|request| request.json().unwrap())
        .collect();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0]["tools"][0]["function"]["name"], "double");
    assert_eq!(
        bodies[1]["messages"],
        json!([
            {"role": "user", "content": "What is 21 doubled?"},
            {"role": "assistant", "content": "", "tool_calls": [{
                "id": "call-a",
                "type": "function",
                "function": {"name": "double", "arguments": "{\"value\":21}"}
            }]},
            {"role": "tool", "tool_call_id": "call-a", "content": "42"}
        ])
    );
}
