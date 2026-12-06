//! An answer as a Chat Completions server streams it.

use serde_json::{Value, json};

use super::{Answer, End, MODEL, Step, Writer};
use crate::testing::reply::Piece;

/// The ID of every chunk of the answer.
const ID: &str = "chatcmpl-mock";

impl Answer {
    /// The answer as Chat Completions chunks: one per piece, the finish, usage, and `[DONE]`.
    pub(in crate::testing) fn chat(&self) -> Vec<Piece> {
        let mut out = Writer::default();
        let mut calls = 0;

        for step in &self.steps {
            match step {
                Step::Text(text) => chunk(&mut out, json!({"content": text}), None),
                Step::Reasoning(text) => {
                    chunk(&mut out, json!({"reasoning_content": text}), None);
                }
                Step::Call {
                    id,
                    name,
                    arguments,
                } => {
                    let call = json!({
                        "index": calls,
                        "id": id,
                        "type": "function",
                        "function": {"name": name, "arguments": arguments},
                    });
                    chunk(&mut out, json!({"tool_calls": [call]}), None);
                    calls += 1;
                }
                Step::Wait(duration) => out.wait(*duration),
            }
        }

        let finish = match &self.end {
            End::Finish if self.calls() => "tool_calls",
            End::Finish => "stop",
            End::Length => "length",
            End::Error(message) => {
                out.data(&json!({"error": {"message": message}}).to_string());
                return out.finish();
            }
            End::Truncated => return out.finish(),
        };

        chunk(&mut out, json!({}), Some(finish));
        if let Some((input, output)) = self.usage {
            let usage = json!({
                "prompt_tokens": input,
                "completion_tokens": output,
                "total_tokens": input + output,
            });
            let data = json!({"id": ID, "model": MODEL, "choices": [], "usage": usage});
            out.data(&data.to_string());
        }
        out.data("[DONE]");

        out.finish()
    }
}

fn chunk(out: &mut Writer, delta: Value, finish: Option<&str>) {
    let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
    let data = json!({"id": ID, "model": MODEL, "choices": [choice]});

    out.data(&data.to_string());
}
