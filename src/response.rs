//! What comes back: events while the answer streams, and the completion at the end.

use std::time::Duration;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Part, ToolCall};

/// Tokens per second is meaningless over a shorter window.
const MIN_RATE_WINDOW: Duration = Duration::from_millis(50);

/// One item of an answer stream: pieces of the answer as they arrive, then the whole answer.
///
/// Pieces are for display. What the next request, or a tool, acts on is in
/// [`Completed`](Self::Completed), which is always the last item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// A piece of the answer, for display.
    Text(String),
    /// A piece of the model's reasoning, for display. Empty from an API that hides the
    /// reasoning.
    Reasoning(Reasoning),
    /// A piece of a tool call, for display only: calls are executable once complete, in
    /// [`Completion::calls`].
    ToolCallDelta(ToolCallDelta),
    /// The whole answer. Always the last item.
    Completed(Completion),
}

/// A piece of a tool call as it streams, or, in [`Completion::cut_calls`], all of a call that
/// arrived before the output limit cut the answer off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolCallDelta {
    /// Which call this piece belongs to; pieces of different calls can interleave.
    pub index: usize,
    /// The call's ID, on the piece that carries it, or once it arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// A piece of the tool's name, or all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A piece of the arguments, or all of them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
}

impl ToolCallDelta {
    /// Creates a piece of the arguments of call `index`, with no ID and no name.
    ///
    /// ```
    /// use svir::ToolCallDelta;
    ///
    /// let mut delta = ToolCallDelta::new(0, r#"{"city":"#);
    /// delta.name = Some("weather".into());
    /// assert_eq!(delta.index, 0);
    /// ```
    pub fn new(index: usize, arguments: impl Into<String>) -> Self {
        Self {
            index,
            id: None,
            name: None,
            arguments: arguments.into(),
        }
    }
}

/// Reasoning, and where in the response it came from.
///
/// The source matters when reasoning is sent back: a server expects its own field back, with
/// its [`signature`](Self::signature) and [`id`](Self::id) unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Reasoning {
    /// Where it came from.
    pub source: ReasoningSource,
    /// The reasoning text. Empty for a redacted thinking block, and for a thinking block whose
    /// text the server did not return.
    pub text: String,
    /// What the server needs back with this reasoning, unchanged: a thinking block's signature,
    /// a redacted block's encrypted data, or a reasoning item's encrypted content. Opaque, and
    /// only for sending back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// The ID the server gave the reasoning, which it needs back with it: a reasoning item's ID
    /// from the Responses API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl Reasoning {
    /// Creates reasoning from `source`, with no signature and no ID: for a stored conversation
    /// replayed, or a test.
    ///
    /// ```
    /// use svir::{Reasoning, ReasoningSource};
    ///
    /// let thinking = Reasoning::new(ReasoningSource::Thinking, "The user wants a river.")
    ///     .signature("EqQBCkYIBxgCKkA...");
    /// assert_eq!(thinking.signature.as_deref(), Some("EqQBCkYIBxgCKkA..."));
    /// ```
    pub fn new(source: ReasoningSource, text: impl Into<String>) -> Self {
        Self {
            source,
            text: text.into(),
            signature: None,
            id: None,
        }
    }

    /// Sets what the server needs back with this reasoning, as the server sent it.
    pub fn signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// Sets the ID the server gave the reasoning, as the server sent it.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
}

/// Where reasoning came from in the response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReasoningSource {
    /// The `reasoning_content` field.
    ReasoningContent,
    /// The `reasoning` field.
    Reasoning,
    /// `<think>...</think>` inside the answer text.
    Think,
    /// A thinking block of the Messages API, with its signature.
    Thinking,
    /// A redacted thinking block of the Messages API: no text, and its encrypted data as the
    /// signature.
    RedactedThinking,
    /// A reasoning item of the Responses API: its summary, or the reasoning's text where the
    /// server returns it, with the item's encrypted content as the signature and its ID.
    Encrypted,
}

/// Why the model stopped: the finish of a [`Completion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FinishReason {
    /// The answer is complete.
    Stop,
    /// The model called tools and waits for their results.
    ToolCalls,
    /// The output limit cut the answer off. Its calls are in [`Completion::cut_calls`], never to
    /// run.
    Length,
    /// The server's content filter stopped the answer, or flagged it after streaming it; the
    /// text that was sent is kept.
    ///
    /// That text may hold what the filter flagged: an asynchronous filter vets it only after it
    /// was streamed, even after the model finished. A caller that shows it withdraws it.
    ContentFilter,
    /// The model refused to answer, and the text is its refusal, for the caller to show. It
    /// does not have the format the request asked for.
    Refusal,
    /// The answer never matched the schema the request holds it to, of a
    /// [`strict`](crate::Tool::strict) tool or of its format, and the server gave up. The newest
    /// Claude models end an answer this way.
    ///
    /// What arrived is not the answer: the text may be JSON cut short, and the calls are in
    /// [`Completion::cut_calls`], never to run. Leave it out of the conversation. The same
    /// request can succeed when sent again.
    SchemaMismatch,
}

/// Token counts, as the server reported them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Usage {
    /// Tokens in the request.
    pub input: u64,
    /// Tokens generated.
    pub output: u64,
    /// The total, when the server reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Tokens of reasoning within `output`, when the server reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    /// Tokens within `input` that the server read from its prompt cache, when it reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    /// Tokens within `input` that the server wrote to its prompt cache, when it reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
}

impl Usage {
    /// Creates usage of `input` and `output` tokens, with none of the optional counts.
    ///
    /// ```
    /// use svir::Usage;
    ///
    /// let usage = Usage::new(120, 30);
    /// assert_eq!(usage.total, None);
    /// ```
    pub fn new(input: u64, output: u64) -> Self {
        Self {
            input,
            output,
            total: None,
            reasoning: None,
            cache_read: None,
            cache_write: None,
        }
    }
}

/// When the first and the last visible text or reasoning arrived, from the start of the response.
///
/// A delta that produced nothing visible, such as a lone `<think>` marker, does not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Timing {
    /// The first visible token.
    #[serde(rename = "first_token_ms", with = "millis")]
    pub first_token: Duration,
    /// The last visible token.
    #[serde(rename = "last_token_ms", with = "millis")]
    pub last_token: Duration,
}

impl Timing {
    /// Creates a timing of the first and last visible tokens, from the start of the response.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::Timing;
    ///
    /// let timing = Timing::new(Duration::from_millis(400), Duration::from_secs(3));
    /// assert!(timing.first_token < timing.last_token);
    /// ```
    pub fn new(first_token: Duration, last_token: Duration) -> Self {
        Self {
            first_token,
            last_token,
        }
    }
}

/// The optional fields a request went without: a Chat Completions server refused them, and the
/// client sent the request again, or a later one from the start, with the rest.
///
/// It says what was not sent, not what the server did instead: a model whose effort was left out
/// reasons as its own default has it. See `ClientBuilder::lean_retry`, which turns this off.
///
/// ```
/// use svir::{Completion, FinishReason};
///
/// let mut done = Completion::new(FinishReason::Stop);
/// assert!(done.left_out.is_empty());
///
/// done.left_out.reasoning = true;
/// assert!(!done.left_out.is_empty());
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LeftOut {
    /// The effort set with [`Request::reasoning`](crate::Request::reasoning).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reasoning: bool,
    /// Asking for token usage. The answer has none, unless the server reports it unasked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usage: bool,
}

impl LeftOut {
    /// Whether everything the request set was sent.
    pub fn is_empty(&self) -> bool {
        !self.reasoning && !self.usage
    }
}

/// A whole answer: what [`Event::Completed`] carries, and what `Client::complete` returns.
///
/// Turned into a [`Message`](crate::Message), or added with
/// [`Request::assistant`](crate::Request::assistant), it keeps everything the next request needs:
/// text, tool calls, and reasoning, in the order they arrived.
///
/// ```
/// use svir::{Completion, FinishReason, Request, ToolCall, ToolResult};
///
/// let mut done = Completion::new(FinishReason::ToolCalls);
/// done.calls = vec![ToolCall::new("call-1", "now", "{}")];
///
/// let results = vec![ToolResult::new("call-1", "12:00")];
/// let next = Request::new("m")
///     .user("What time is it?")
///     .assistant(done)
///     .tool_results(results);
/// assert_eq!(next.messages.len(), 3);
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Completion {
    /// Why the model stopped.
    pub finish: FinishReason,
    /// The answer.
    #[serde(default)]
    pub text: String,
    /// Reasoning in order of first appearance: one entry per source from Chat Completions, one
    /// per thinking block from the Messages API, one per reasoning item from the Responses API.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning: Vec<Reasoning>,
    /// Tool calls, complete and in order. Empty when the answer stopped short: its calls are in
    /// [`cut_calls`](Self::cut_calls).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<ToolCall>,
    /// The calls of an answer that stopped short, in order: at the output limit, a
    /// [`FinishReason::Length`], or on the Messages API at a [`FinishReason::Refusal`] or a
    /// [`FinishReason::SchemaMismatch`]. Each is kept as far as it arrived, its ID and name only
    /// if they did. For display and records, never to run; the next request leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut_calls: Vec<ToolCallDelta>,
    /// The text, reasoning, and tool calls in the order they arrived, each text block its own
    /// part: what goes back to the server, as it came. Empty means reasoning, then text, then
    /// calls, the order Chat Completions always has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    /// Token counts, when the server reported them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// When visible tokens arrived, when there were any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
    /// The provider's ID of the response, from its `request-id` or `x-request-id` header, when
    /// it sent one: kept with the answer, so that a stored conversation can still be traced.
    /// Set by the client; a decoder alone has no headers to read it from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The optional fields the request set and the client did not send, because the model
    /// refused them. Set by the client.
    #[serde(default, skip_serializing_if = "LeftOut::is_empty")]
    pub left_out: LeftOut,
}

impl Completion {
    /// Creates an empty answer that stopped for `finish`: for a stored conversation replayed,
    /// or a test.
    pub fn new(finish: FinishReason) -> Self {
        Self {
            finish,
            text: String::new(),
            reasoning: Vec::new(),
            calls: Vec::new(),
            cut_calls: Vec::new(),
            parts: Vec::new(),
            usage: None,
            timing: None,
            request_id: None,
            left_out: LeftOut::default(),
        }
    }

    /// Parses the answer's text as JSON into `T`, as asked for with
    /// [`Request::response_format`](crate::Request::response_format).
    ///
    /// Only a whole answer is parsed, one that finished with [`FinishReason::Stop`]; any other
    /// finish is an error before the text is read. Valid JSON is not enough: an answer the output
    /// limit cut off can be valid, a number cut short for one, and a refusal or a filtered answer
    /// is not the answer asked for. Read such text with `serde_json` when it is wanted anyway.
    ///
    /// Nothing else checks the answer against the format: `T` is what it is checked against. The
    /// text alone is read, so an answer a server sent as reasoning with no text does not parse.
    ///
    /// # Errors
    ///
    /// Fails for a finish other than [`FinishReason::Stop`], and for text that is not JSON `T`
    /// deserializes from.
    ///
    /// ```
    /// use serde::Deserialize;
    /// use svir::{Completion, FinishReason};
    ///
    /// #[derive(Deserialize)]
    /// struct River {
    ///     name: String,
    /// }
    ///
    /// let mut done = Completion::new(FinishReason::Stop);
    /// done.text = r#"{"name": "Svir"}"#.into();
    /// assert_eq!(done.parse::<River>()?.name, "Svir");
    ///
    /// done.finish = FinishReason::Length;
    /// assert!(done.parse::<River>().is_err());
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    pub fn parse<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        if self.finish != FinishReason::Stop {
            return Err(serde::de::Error::custom(format_args!(
                "the answer is not whole: it finished with {:?}",
                self.finish
            )));
        }

        serde_json::from_str(&self.text)
    }

    /// Output tokens per second, from the first visible token to the last.
    ///
    /// `None` without usage or timing, with one output token or fewer, or over a window shorter
    /// than 50 ms: there is no honest rate then.
    ///
    /// ```
    /// use std::time::Duration;
    /// use svir::{Completion, FinishReason, Timing, Usage};
    ///
    /// let mut done = Completion::new(FinishReason::Stop);
    /// done.usage = Some(Usage::new(10, 100));
    /// done.timing = Some(Timing::new(Duration::from_secs(1), Duration::from_secs(3)));
    /// assert_eq!(done.tokens_per_second(), Some(50.0));
    /// ```
    pub fn tokens_per_second(&self) -> Option<f64> {
        let usage = self.usage.as_ref()?;
        let timing = self.timing.as_ref()?;
        let window = timing.last_token.checked_sub(timing.first_token)?;
        (usage.output > 1 && window >= MIN_RATE_WINDOW)
            .then_some(usage.output as f64 / window.as_secs_f64())
    }
}

/// A `Duration` as whole milliseconds.
mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        value: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let millis = u64::try_from(value.as_millis()).unwrap_or(u64::MAX);
        serializer.serialize_u64(millis)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(output: u64, first_ms: u64, last_ms: u64) -> Completion {
        let mut done = Completion::new(FinishReason::Stop);
        done.usage = Some(Usage::new(10, output));
        done.timing = Some(Timing::new(
            Duration::from_millis(first_ms),
            Duration::from_millis(last_ms),
        ));
        done
    }

    #[test]
    fn the_rate_runs_from_the_first_visible_token_to_the_last() {
        let rate = timed(100, 2_000, 4_000).tokens_per_second().unwrap();
        assert!((rate - 50.0).abs() < 1e-9, "{rate}");
    }

    #[test]
    fn only_a_whole_answer_parses() {
        #[derive(Debug, PartialEq, Deserialize)]
        struct Weather {
            celsius: f64,
        }

        let mut done = Completion::new(FinishReason::Stop);
        // A server that separates reasoning may start the answer with line breaks (D31).
        done.text = "\n\n{\"celsius\": 12.5}".into();
        assert_eq!(done.parse::<Weather>().unwrap(), Weather { celsius: 12.5 });

        // Valid JSON is not enough: "12" may be what the output limit left of "123".
        done.text = "12".into();
        assert_eq!(done.parse::<u32>().unwrap(), 12);
        for finish in [
            FinishReason::Length,
            FinishReason::ToolCalls,
            FinishReason::ContentFilter,
            FinishReason::Refusal,
            FinishReason::SchemaMismatch,
        ] {
            done.finish = finish;
            let error = done.parse::<u32>().unwrap_err();
            assert!(
                error.to_string().contains(&format!("{finish:?}")),
                "{error}"
            );
        }
    }

    #[test]
    fn there_is_no_honest_rate_for_one_token_or_a_short_window() {
        assert_eq!(timed(1, 0, 1_000).tokens_per_second(), None);
        assert_eq!(timed(12, 100, 149).tokens_per_second(), None);
        assert!(timed(12, 100, 150).tokens_per_second().is_some());
        assert_eq!(
            Completion::new(FinishReason::Stop).tokens_per_second(),
            None
        );
    }
}
