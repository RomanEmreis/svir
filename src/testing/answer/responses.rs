//! An answer as the Responses API streams it.

use serde_json::{Value, json};

use super::{Answer, End, MODEL, Step, Writer};
use crate::testing::reply::Piece;

/// The text content type of each kind of item.
const OUTPUT_TEXT: &str = "output_text";
const REASONING_TEXT: &str = "reasoning_text";

/// The kinds of item that carry text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Message,
    Reasoning,
}

impl Kind {
    /// The type of its content part.
    fn content(self) -> &'static str {
        match self {
            Self::Message => OUTPUT_TEXT,
            Self::Reasoning => REASONING_TEXT,
        }
    }
}

/// An item of text being written: its kind, its ID, and its text so far.
struct Open {
    kind: Kind,
    id: String,
    text: String,
}

impl Answer {
    /// The answer as Responses events: an item for each run of text or reasoning and for each
    /// call, then the terminal event with the items and usage.
    pub(in crate::testing) fn responses(&self) -> Vec<Piece> {
        let mut out = Items::default();
        out.response("response.created", "in_progress", Vec::new(), json!({}));

        for step in &self.steps {
            match step {
                Step::Text(text) => out.text(Kind::Message, text),
                Step::Reasoning(text) => out.text(Kind::Reasoning, text),
                Step::Call {
                    id,
                    name,
                    arguments,
                } => out.call(id, name, arguments),
                Step::Wait(duration) => out.writer.wait(*duration),
            }
        }

        let usage = self.usage.map(|(input, output)| {
            json!({
                "input_tokens": input,
                "output_tokens": output,
                "total_tokens": input + output,
            })
        });
        match &self.end {
            End::Finish => {
                out.close();
                let done = std::mem::take(&mut out.done);
                out.response(
                    "response.completed",
                    "completed",
                    done,
                    json!({"usage": usage}),
                );
            }
            End::Length => {
                // The limit leaves the item it cut short open.
                let done = std::mem::take(&mut out.done);
                let details = json!({"reason": "max_output_tokens"});
                out.response(
                    "response.incomplete",
                    "incomplete",
                    done,
                    json!({"usage": usage, "incomplete_details": details}),
                );
            }
            End::Error(message) => {
                let done = std::mem::take(&mut out.done);
                let error = json!({"code": "server_error", "message": message});
                out.response("response.failed", "failed", done, json!({"error": error}));
            }
            End::Truncated => {}
        }

        out.writer.finish()
    }
}

/// The items written so far, and the one still open.
#[derive(Default)]
struct Items {
    writer: Writer,
    sequence: u64,
    /// The items done, as the terminal event lists them.
    done: Vec<Value>,
    open: Option<Open>,
}

impl Items {
    /// An event of type `name`, numbered in sequence.
    fn event(&mut self, name: &str, mut data: Value) {
        if let Some(object) = data.as_object_mut() {
            object.insert("sequence_number".to_owned(), Value::from(self.sequence));
        }

        self.sequence += 1;
        self.writer.typed(name, data);
    }

    /// An event that carries the response, with `status`, the items in `output`, and `extra`.
    fn response(&mut self, name: &str, status: &str, output: Vec<Value>, extra: Value) {
        let mut response = json!({
            "id": "resp_mock",
            "object": "response",
            "created_at": 0,
            "status": status,
            "model": MODEL,
            "output": output,
            "store": false,
            "usage": null,
        });
        if let (Some(response), Value::Object(extra)) = (response.as_object_mut(), extra) {
            response.extend(extra);
        }

        self.event(name, json!({"response": response}));
    }

    /// The index the next item takes, or the open one has.
    fn index(&self) -> usize {
        self.done.len()
    }

    /// A piece of text for an item of `kind`, opening one if the open item is of another kind.
    fn text(&mut self, kind: Kind, text: &str) {
        if self.open.as_ref().is_none_or(|open| open.kind != kind) {
            self.close();
            self.begin(kind);
        }

        let index = self.index();
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.text.push_str(text);
        let id = open.id.clone();

        let name = match kind {
            Kind::Message => "response.output_text.delta",
            Kind::Reasoning => "response.reasoning_text.delta",
        };
        self.event(
            name,
            json!({"item_id": id, "output_index": index, "content_index": 0, "delta": text}),
        );
    }

    /// Opens an item of `kind` with one empty content part.
    fn begin(&mut self, kind: Kind) {
        let index = self.index();
        let id = match kind {
            Kind::Message => format!("msg_{}", index + 1),
            Kind::Reasoning => format!("rs_{}", index + 1),
        };

        let item = item(kind, &id, "in_progress", Vec::new());
        self.event(
            "response.output_item.added",
            json!({"output_index": index, "item": item}),
        );
        let part = json!({"type": kind.content(), "text": ""});
        self.event(
            "response.content_part.added",
            json!({"item_id": id, "output_index": index, "content_index": 0, "part": part}),
        );

        self.open = Some(Open {
            kind,
            id,
            text: String::new(),
        });
    }

    /// Finishes the open item, if any.
    fn close(&mut self) {
        let Some(Open { kind, id, text }) = self.open.take() else {
            return;
        };

        let index = self.index();
        let name = match kind {
            Kind::Message => "response.output_text.done",
            Kind::Reasoning => "response.reasoning_text.done",
        };
        self.event(
            name,
            json!({"item_id": id, "output_index": index, "content_index": 0, "text": text}),
        );
        let part = json!({"type": kind.content(), "text": text});
        self.event(
            "response.content_part.done",
            json!({"item_id": id, "output_index": index, "content_index": 0, "part": part}),
        );
        let item = item(kind, &id, "completed", vec![part]);
        self.done_item(item);
    }

    /// A function call, whole.
    fn call(&mut self, call_id: &str, name: &str, arguments: &str) {
        self.close();
        let index = self.index();
        let id = format!("fc_{}", index + 1);
        let call = |status: &str, arguments: &str| {
            json!({
                "id": id,
                "type": "function_call",
                "status": status,
                "arguments": arguments,
                "call_id": call_id,
                "name": name,
            })
        };

        self.event(
            "response.output_item.added",
            json!({"output_index": index, "item": call("in_progress", "")}),
        );
        self.event(
            "response.function_call_arguments.delta",
            json!({"item_id": id, "output_index": index, "delta": arguments}),
        );
        self.event(
            "response.function_call_arguments.done",
            json!({"item_id": id, "output_index": index, "arguments": arguments}),
        );
        self.done_item(call("completed", arguments));
    }

    fn done_item(&mut self, item: Value) {
        let index = self.index();
        self.event(
            "response.output_item.done",
            json!({"output_index": index, "item": item}),
        );

        self.done.push(item);
    }
}

/// An item of text with `status` and `content`.
fn item(kind: Kind, id: &str, status: &str, content: Vec<Value>) -> Value {
    match kind {
        Kind::Message => json!({
            "id": id,
            "type": "message",
            "status": status,
            "role": "assistant",
            "content": content,
        }),
        Kind::Reasoning => json!({
            "id": id,
            "type": "reasoning",
            "summary": [],
            "content": content,
            "encrypted_content": null,
        }),
    }
}
