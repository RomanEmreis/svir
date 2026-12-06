//! An answer as the Messages API streams it.

use serde_json::{Value, json};

use super::{Answer, End, MODEL, Step, Writer};
use crate::testing::reply::Piece;

/// The signature of every thinking block.
const SIGNATURE: &str = "mock-signature";

/// The content block being written.
enum Block {
    Text,
    Thinking,
    ToolUse,
}

impl Answer {
    /// The answer as Messages events: a block for each run of text or reasoning and for each
    /// call, then the stop reason with usage, and `message_stop`.
    pub(in crate::testing) fn messages(&self) -> Vec<Piece> {
        let mut out = Writer::default();
        let (input, output) = self.usage.unwrap_or_default();
        let mut blocks = Blocks::default();

        let message = json!({
            "id": "msg_mock",
            "type": "message",
            "role": "assistant",
            "model": MODEL,
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": {"input_tokens": input, "output_tokens": 0},
        });
        out.typed("message_start", json!({"message": message}));

        for step in &self.steps {
            match step {
                Step::Text(text) => {
                    if !matches!(blocks.open, Some(Block::Text)) {
                        blocks.start(&mut out, Block::Text, json!({"type": "text", "text": ""}));
                    }
                    blocks.delta(&mut out, json!({"type": "text_delta", "text": text}));
                }
                Step::Reasoning(text) => {
                    if !matches!(blocks.open, Some(Block::Thinking)) {
                        let block = json!({"type": "thinking", "thinking": "", "signature": ""});
                        blocks.start(&mut out, Block::Thinking, block);
                    }
                    blocks.delta(
                        &mut out,
                        json!({"type": "thinking_delta", "thinking": text}),
                    );
                }
                Step::Call {
                    id,
                    name,
                    arguments,
                } => {
                    let block = json!({"type": "tool_use", "id": id, "name": name, "input": {}});
                    blocks.start(&mut out, Block::ToolUse, block);
                    blocks.delta(
                        &mut out,
                        json!({"type": "input_json_delta", "partial_json": arguments}),
                    );
                    blocks.stop(&mut out);
                }
                Step::Wait(duration) => out.wait(*duration),
            }
        }

        let stop_reason = match &self.end {
            End::Finish if self.calls() => "tool_use",
            End::Finish => "end_turn",
            End::Length => "max_tokens",
            End::Error(message) => {
                let error = json!({"type": "api_error", "message": message});
                out.typed("error", json!({"error": error}));
                return out.finish();
            }
            End::Truncated => return out.finish(),
        };

        blocks.stop(&mut out);
        let delta = json!({"stop_reason": stop_reason, "stop_sequence": null});
        let usage = json!({"output_tokens": output});
        out.typed("message_delta", json!({"delta": delta, "usage": usage}));
        out.typed("message_stop", json!({}));

        out.finish()
    }
}

/// The content blocks written so far, and the one still open.
#[derive(Default)]
struct Blocks {
    count: usize,
    open: Option<Block>,
}

impl Blocks {
    /// Stops the open block, if any, and starts the next.
    fn start(&mut self, out: &mut Writer, kind: Block, block: Value) {
        self.stop(out);
        let index = self.count;
        out.typed(
            "content_block_start",
            json!({"index": index, "content_block": block}),
        );

        self.open = Some(kind);
    }

    fn delta(&mut self, out: &mut Writer, delta: Value) {
        let index = self.count;
        out.typed(
            "content_block_delta",
            json!({"index": index, "delta": delta}),
        );
    }

    /// Stops the open block, signing it first if it is thinking.
    fn stop(&mut self, out: &mut Writer) {
        let Some(open) = self.open.take() else {
            return;
        };

        if matches!(open, Block::Thinking) {
            self.delta(
                out,
                json!({"type": "signature_delta", "signature": SIGNATURE}),
            );
        }
        let index = self.count;
        out.typed("content_block_stop", json!({"index": index}));
        self.count += 1;
    }
}
