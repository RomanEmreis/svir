//! A common answer in neutral terms, and how each wire API streams it.

use std::time::Duration;

use bytes::Bytes;
use serde_json::Value;

use super::reply::Piece;

mod chat;
mod messages;
mod responses;

/// The model the scripted server names in its answers.
const MODEL: &str = "mock";

/// An answer, as a test describes it: what the model says, in order, and how the answer ends.
///
/// It is written for a wire API with [`Reply::openai`](super::Reply::openai),
/// [`Reply::openai_responses`](super::Reply::openai_responses), or
/// [`Reply::anthropic`](super::Reply::anthropic), as the server of that API streams it. Each
/// piece of text or reasoning is a delta of its own, so the client sees the pieces as given.
///
/// By default the answer finishes: with [`FinishReason::ToolCalls`](crate::FinishReason) when it
/// calls a tool, with [`FinishReason::Stop`](crate::FinishReason) otherwise.
///
/// ```
/// use svir::testing::Answer;
///
/// let answer = Answer::new()
///     .reasoning("The user wants the weather.")
///     .text("Let me check.")
///     .tool_call("call-1", "weather", r#"{"city":"Paris"}"#)
///     .usage(120, 30);
/// # let _ = answer;
/// ```
#[derive(Debug, Clone, Default)]
pub struct Answer {
    steps: Vec<Step>,
    usage: Option<(u64, u64)>,
    end: End,
}

/// One step of an answer.
#[derive(Debug, Clone)]
enum Step {
    Text(String),
    Reasoning(String),
    Call {
        id: String,
        name: String,
        arguments: String,
    },
    Wait(Duration),
}

/// How an answer ends.
#[derive(Debug, Clone, Default)]
enum End {
    /// It finishes, for its tool calls or because it is complete.
    #[default]
    Finish,
    /// The output limit cut it off.
    Length,
    /// The server fails it with an error inside the stream.
    Error(String),
    /// It stops short, with nothing to say it is over.
    Truncated,
}

impl Answer {
    /// An answer with nothing in it yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A piece of the answer's text.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.steps.push(Step::Text(text.into()));
        self
    }

    /// A piece of reasoning, as the wire API carries it: `reasoning_content` for Chat
    /// Completions, a reasoning item with its text for the Responses API, and a thinking block,
    /// signed `mock-signature`, for the Messages API.
    pub fn reasoning(mut self, text: impl Into<String>) -> Self {
        self.steps.push(Step::Reasoning(text.into()));
        self
    }

    /// A tool call, whole: `arguments` is the JSON text the model wrote, as it wrote it.
    pub fn tool_call(
        mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        self.steps.push(Step::Call {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        });
        self
    }

    /// A pause before what comes next: for timeouts, and for tests that watch the answer arrive.
    pub fn wait(mut self, duration: Duration) -> Self {
        self.steps.push(Step::Wait(duration));
        self
    }

    /// The token counts the server reports with the answer. Without them it reports none, but
    /// the Messages API, which always reports usage, reports zero.
    pub fn usage(mut self, input: u64, output: u64) -> Self {
        self.usage = Some((input, output));
        self
    }

    /// The output limit cuts the answer off: it finishes with
    /// [`FinishReason::Length`](crate::FinishReason), and its calls are cut calls, never to run.
    pub fn length(mut self) -> Self {
        self.end = End::Length;
        self
    }

    /// The server fails the answer with an error inside the stream, with this message, after
    /// what came before. The client reads it as
    /// [`ErrorKind::Server`](crate::ErrorKind::Server), or as
    /// [`ErrorKind::ContextOverflow`](crate::ErrorKind::ContextOverflow) if the message tells of an
    /// overflow.
    pub fn error(mut self, message: impl Into<String>) -> Self {
        self.end = End::Error(message.into());
        self
    }

    /// The answer stops short, with nothing to say it is over: the client reads it as
    /// [`ErrorKind::TruncatedStream`](crate::ErrorKind::TruncatedStream) once the response ends.
    /// With [`Reply::stall`](super::Reply::stall), the response stays open instead.
    pub fn truncated(mut self) -> Self {
        self.end = End::Truncated;
        self
    }

    /// Whether the answer calls a tool.
    fn calls(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step, Step::Call { .. }))
    }
}

/// An answer stream as it is written: server-sent events, in pieces split by the waits.
#[derive(Default)]
struct Writer {
    pieces: Vec<Piece>,
    pending: String,
}

impl Writer {
    /// An event with only data.
    fn data(&mut self, data: &str) {
        self.pending.push_str("data: ");
        self.pending.push_str(data);
        self.pending.push_str("\n\n");
    }

    /// An event of type `name`, which its data names as its `type` too.
    fn typed(&mut self, name: &str, mut data: Value) {
        if let Some(object) = data.as_object_mut() {
            object.insert("type".to_owned(), Value::from(name));
        }

        self.pending.push_str("event: ");
        self.pending.push_str(name);
        self.pending.push('\n');
        self.data(&data.to_string());
    }

    fn wait(&mut self, duration: Duration) {
        self.flush();
        self.pieces.push(Piece::Wait(duration));
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            self.pieces.push(Piece::Bytes(Bytes::from(pending)));
        }
    }

    fn finish(mut self) -> Vec<Piece> {
        self.flush();
        self.pieces
    }
}
