//! The serde form of the public types is a contract (D22). These tests pin it, and check that the
//! conformance suite's outcome notation is that same form.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use serde_json::{Value, json};
use svir::prelude::*;
use svir::{Cache, ReasoningSource, Timing, ToolCallDelta};

fn outcomes(dir: &Path) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let case: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut push = |outcome: &Value| found.push((name.clone(), outcome.clone()));
        let expect = &case["expect"];
        if expect.get("strict").is_some() {
            push(&expect["strict"]);
            if expect["lenient"].is_object() {
                push(&expect["lenient"]);
            }
        } else {
            for call in case["calls"].as_array().into_iter().flatten() {
                push(&call["expect"]);
            }
        }
    }
    found
}

#[test]
fn conformance_completions_are_the_serde_form_of_completion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance");
    let mut checked = 0;
    for dir in [
        "decoder",
        "transport",
        "anthropic/decoder",
        "anthropic/transport",
    ] {
        for (name, outcome) in outcomes(&root.join(dir)) {
            let Some(expected) = outcome.get("completion") else {
                continue;
            };
            let completion: Completion =
                serde_json::from_value(expected.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut expected = expected.clone();
            expected
                .as_object_mut()
                .unwrap()
                .entry("text")
                .or_insert(json!(""));
            assert_eq!(
                serde_json::to_value(&completion).unwrap(),
                expected,
                "{name}"
            );
            checked += 1;
        }
    }
    assert!(checked > 30, "only {checked} completions found");
}

#[test]
fn conformance_error_kinds_are_the_serde_form_of_error_kind() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance");
    let mut checked = 0;
    for dir in [
        "decoder",
        "encoder",
        "transport",
        "anthropic/decoder",
        "anthropic/encoder",
        "anthropic/transport",
    ] {
        for (name, outcome) in outcomes(&root.join(dir)) {
            let Some(kind) = outcome.get("error") else {
                continue;
            };
            let parsed: ErrorKind = serde_json::from_value(kind.clone())
                .unwrap_or_else(|e| panic!("{name}: {kind} {e}"));
            assert_eq!(&serde_json::to_value(parsed).unwrap(), kind);
            checked += 1;
        }
    }
    assert!(checked > 30, "only {checked} errors found");
}

#[test]
fn a_request_serializes_as_documented() {
    let request = Request::new("m")
        .system("Be brief.")
        .reasoning(Effort::XHigh)
        .max_tokens(16)
        .message(
            Message::user("Compare")
                .with(Image::path("a.png"))
                .with(Image::bytes(vec![1u8, 2, 3], "image/jpeg"))
                .with(TextFile::text("notes.txt", "hi"))
                .with(TextFile::path("diff.patch").escaped_len(120)),
        )
        .tool_result("call-a", "42")
        .tool_results([ToolResult::error("call-b", "no tool named lookup")]);

    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
        value,
        json!({
            "model": "m",
            "system": "Be brief.",
            "messages": [
                {"role": "user", "parts": [
                    {"text": "Compare"},
                    {"image": {"path": "a.png", "media_type": "image/png"}},
                    {"image": {"bytes": "AQID", "media_type": "image/jpeg"}},
                    {"file": {"name": "notes.txt", "bytes": "aGk="}},
                    {"file": {"name": "diff.patch", "path": "diff.patch", "escaped_len": 120}}
                ]},
                {"role": "tool", "parts": [{"tool_result": {"call_id": "call-a", "content": "42"}}]},
                {"role": "tool", "parts": [{"tool_result": {
                    "call_id": "call-b", "content": "no tool named lookup", "is_error": true
                }}]}
            ],
            "max_tokens": 16,
            "reasoning": "xhigh"
        })
    );
    let back: Request = serde_json::from_value(value).unwrap();
    assert_eq!(back, request);
}

#[test]
fn cache_marks_and_a_system_message_serialize_as_documented() {
    let request = Request::new("m")
        .cache(Cache::Short)
        .cache_system(Cache::Long)
        .message(Message::user("hi").cache(Cache::Short))
        .message(Message::system("Answer in French."));

    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
        value,
        json!({
            "model": "m",
            "messages": [
                {"role": "user", "parts": [{"text": "hi"}], "cache": "short"},
                {"role": "system", "parts": [{"text": "Answer in French."}]}
            ],
            "cache": "short",
            "cache_system": "long"
        })
    );
    let back: Request = serde_json::from_value(value).unwrap();
    assert_eq!(back, request);
}

#[test]
fn events_serialize_as_documented() {
    let mut delta = ToolCallDelta::new(1, r#"{"value":"#);
    delta.id = Some("call-b".into());

    let mut done = Completion::new(FinishReason::Stop);
    done.text = "42".into();
    done.usage = Some(Usage::new(24, 3));
    done.timing = Some(Timing::new(
        std::time::Duration::from_millis(120),
        std::time::Duration::from_millis(480),
    ));

    let events = [
        Event::Text("4".into()),
        Event::Reasoning(Reasoning::new(ReasoningSource::Think, "why")),
        Event::ToolCallDelta(delta),
        Event::Completed(done),
    ];
    assert_eq!(
        serde_json::to_value(&events).unwrap(),
        json!([
            {"text": "4"},
            {"reasoning": {"source": "think", "text": "why"}},
            {"tool_call_delta": {"index": 1, "id": "call-b", "arguments": "{\"value\":"}},
            {"completed": {
                "finish": "stop",
                "text": "42",
                "usage": {"input": 24, "output": 3},
                "timing": {"first_token_ms": 120, "last_token_ms": 480}
            }}
        ])
    );
}

#[test]
fn a_request_id_serializes_only_when_there_is_one() {
    let mut done = Completion::new(FinishReason::Stop);
    done.request_id = Some("req_011CXa1".into());
    assert_eq!(
        serde_json::to_value(&done).unwrap(),
        json!({"finish": "stop", "text": "", "request_id": "req_011CXa1"})
    );

    // Completions stored by 0.2.2 and earlier have none, and read as they were.
    let stored: Completion = serde_json::from_value(json!({"finish": "stop"})).unwrap();
    assert_eq!(stored, Completion::new(FinishReason::Stop));
}

#[test]
fn what_was_left_out_serializes_only_when_something_was() {
    let mut done = Completion::new(FinishReason::Stop);
    assert_eq!(
        serde_json::to_value(&done).unwrap(),
        json!({"finish": "stop", "text": ""})
    );

    done.left_out.reasoning = true;
    let stored = json!({"finish": "stop", "text": "", "left_out": {"reasoning": true}});
    assert_eq!(serde_json::to_value(&done).unwrap(), stored);
    assert_eq!(serde_json::from_value::<Completion>(stored).unwrap(), done);
}

#[test]
fn cached_tokens_serialize_only_when_reported() {
    let mut usage = Usage::new(3000, 12);
    usage.cache_read = Some(2048);
    usage.cache_write = Some(0);
    assert_eq!(
        serde_json::to_value(usage).unwrap(),
        json!({"input": 3000, "output": 12, "cache_read": 2048, "cache_write": 0})
    );

    // Usage stored by 0.2.3 and earlier has neither, and reads as it was.
    let stored: Usage = serde_json::from_value(json!({"input": 24, "output": 3})).unwrap();
    assert_eq!(stored, Usage::new(24, 3));
}

#[test]
fn a_tool_serializes_strict_only_when_it_is() {
    let tool = Tool::new("now", "The time.");
    let mut form = json!({
        "name": "now",
        "description": "The time.",
        "input_schema": {"type": "object", "properties": {}}
    });
    assert_eq!(serde_json::to_value(&tool).unwrap(), form);

    // Tools stored by 0.2.3 and earlier say nothing of it, and read as they were.
    let stored: Tool = serde_json::from_value(form.clone()).unwrap();
    assert_eq!(stored, tool);

    form["strict"] = json!(true);
    assert_eq!(serde_json::to_value(tool.strict(true)).unwrap(), form);
}

#[test]
fn signed_reasoning_and_parts_serialize_as_documented() {
    let thinking = Reasoning::new(ReasoningSource::Thinking, "plan").signature("sig");
    let redacted = Reasoning::new(ReasoningSource::RedactedThinking, "").signature("enc");
    let call = ToolCall::new("toolu_1", "now", "{}");

    let mut done = Completion::new(FinishReason::ToolCalls);
    done.text = "Checking.".into();
    done.reasoning = vec![thinking.clone(), redacted.clone()];
    done.calls = vec![call.clone()];
    done.parts = vec![
        Part::Reasoning(thinking),
        Part::Reasoning(redacted),
        Part::Text("Checking.".into()),
        Part::ToolCall(call),
    ];

    let thinking = json!({"source": "thinking", "text": "plan", "signature": "sig"});
    let redacted = json!({"source": "redacted_thinking", "text": "", "signature": "enc"});
    let call = json!({"id": "toolu_1", "name": "now", "arguments": "{}"});
    assert_eq!(
        serde_json::to_value(&done).unwrap(),
        json!({
            "finish": "tool_calls",
            "text": "Checking.",
            "reasoning": [thinking, redacted],
            "calls": [call],
            "parts": [
                {"reasoning": thinking},
                {"reasoning": redacted},
                {"text": "Checking."},
                {"tool_call": call}
            ]
        })
    );

    // A reasoning item of the Responses API keeps its ID beside its encrypted content (D59).
    let item = Reasoning::new(ReasoningSource::Encrypted, "plan")
        .signature("enc")
        .id("rs_1");
    assert_eq!(
        serde_json::to_value(&item).unwrap(),
        json!({"source": "encrypted", "text": "plan", "signature": "enc", "id": "rs_1"})
    );

    // Reasoning and completions stored by 0.1 have neither field, and read as they were.
    let stored: Reasoning =
        serde_json::from_value(json!({"source": "reasoning", "text": "x"})).unwrap();
    assert_eq!(stored, Reasoning::new(ReasoningSource::Reasoning, "x"));
    let stored: Completion = serde_json::from_value(json!({"finish": "stop"})).unwrap();
    assert!(stored.parts.is_empty());
}

#[test]
fn what_the_answer_must_meet_serializes_as_documented() {
    let choices = [
        ToolChoice::Auto,
        ToolChoice::None,
        ToolChoice::Required,
        ToolChoice::tool("lookup"),
    ];
    assert_eq!(
        serde_json::to_value(&choices).unwrap(),
        json!(["auto", "none", "required", {"tool": "lookup"}])
    );

    let weather = json!({"type": "object"});
    let formats = [
        ResponseFormat::Text,
        ResponseFormat::Json,
        Schema::new("weather", weather.clone()).into(),
        Schema::new("weather", weather.clone()).strict(true).into(),
    ];
    assert_eq!(
        serde_json::to_value(&formats).unwrap(),
        json!([
            "text",
            "json",
            {"schema": {"name": "weather", "schema": weather}},
            {"schema": {"name": "weather", "schema": weather, "strict": true}}
        ])
    );

    // The defaults are left out of a request; anything else is kept.
    let request = Request::new("m")
        .tool(Tool::new("lookup", "Look up a value."))
        .tool_choice(ToolChoice::Required)
        .response_format(ResponseFormat::Json);
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["tool_choice"], "required");
    assert_eq!(value["response_format"], "json");
    let back: Request = serde_json::from_value(value).unwrap();
    assert_eq!(back, request);
}

#[test]
fn every_effort_serializes_as_documented() {
    let levels = [
        Effort::Off,
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];
    let value = serde_json::to_value(levels).unwrap();
    assert_eq!(
        value,
        json!(["off", "minimal", "low", "medium", "high", "xhigh", "max"])
    );
    let back: Vec<Effort> = serde_json::from_value(value).unwrap();
    assert_eq!(back, levels);
}

#[test]
fn conformance_requests_use_the_serde_form_of_what_the_answer_must_meet() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance");
    let mut checked = 0;
    for dir in ["encoder", "transport"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let case: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let calls = case["calls"].as_array().into_iter().flatten();
            let requests = std::iter::once(&case["request"]).chain(calls.map(|c| &c["request"]));
            for request in requests {
                if let Some(choice) = request.get("tool_choice") {
                    let parsed: ToolChoice = serde_json::from_value(choice.clone())
                        .unwrap_or_else(|e| panic!("{name}: {choice} {e}"));
                    assert_eq!(&serde_json::to_value(parsed).unwrap(), choice, "{name}");
                    checked += 1;
                }
                if let Some(format) = request.get("response_format") {
                    let parsed: ResponseFormat = serde_json::from_value(format.clone())
                        .unwrap_or_else(|e| panic!("{name}: {format} {e}"));
                    assert_eq!(&serde_json::to_value(parsed).unwrap(), format, "{name}");
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 10, "only {checked} found");
}
