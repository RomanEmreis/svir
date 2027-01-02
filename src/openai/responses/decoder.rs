//! The Responses answer stream, decoded.

use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use serde_json::{Map, Value};

use super::wire::{
    ARGUMENTS, CALL_ID, CONTENT, CONTENT_INDEX, DELTA, ENCRYPTED_CONTENT, FUNCTION_CALL, ID, ITEM,
    MESSAGE, NAME, OUTPUT_INDEX, OUTPUT_TEXT, PART, REASONING, REASONING_TEXT, REFUSAL, RESPONSE,
    STATUS, SUMMARY, SUMMARY_INDEX, TEXT,
};
use crate::{
    Completion, Error, ErrorKind, Event, FinishReason, Limits, Mode, Part, Reasoning,
    ReasoningSource, Think, Timing, ToolCall, ToolCallDelta, Usage,
    decode::{Gaps, PartialCall, check_parts, over_call_limit, settle},
    overflow::{error_event, server_error, wrapped_error},
    sse::{self, Framer},
    think::ThinkSplitter,
    wire::{ERROR, TYPE},
};

/// What joins the parts of a summary, or of a reasoning item's text (D59).
const PARAGRAPH: &str = "\n\n";

/// The status of a response, or of an item, that stopped short.
const INCOMPLETE: &str = "incomplete";

/// Where a response says why it stopped short.
const INCOMPLETE_REASON: &str = "/incomplete_details/reason";

/// Reads a Responses answer stream: bytes in, events out.
///
/// It does no I/O, so it can read a stream it owns or one it forwards elsewhere unchanged. Feed
/// bytes with [`push`](Self::push) in the order they arrive, then call [`finish`](Self::finish)
/// at the end of the input.
///
/// The outcome does not depend on how the bytes are chunked: events come in wire order, an error
/// comes after every event decoded before it, and [`Event::Completed`] is the last item. Bytes
/// after the response ends are not read. The completion keeps its items in the order they came,
/// in [`Completion::parts`], so that they go back to the server as they were.
///
/// ```
/// use svir::openai::responses::Decoder;
/// use svir::Event;
///
/// let mut decoder = Decoder::strict();
/// let wire = concat!(
///     "event: response.created\n",
///     "data: {\"type\":\"response.created\",\"response\":{\"status\":\"in_progress\"}}\n\n",
///     "event: response.output_item.added\n",
///     "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"content\":[]}}\n\n",
///     "event: response.output_text.delta\n",
///     "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"Hi\"}\n\n",
///     "event: response.output_item.done\n",
///     "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
///     "event: response.completed\n",
///     "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1,\"total_tokens\":6}}}\n\n",
/// );
/// let events: Vec<Event> = decoder.push(wire.as_bytes()).into_iter().collect::<Result<_, _>>()?;
/// decoder.finish()?;
///
/// let Some(Event::Completed(done)) = events.last() else { unreachable!() };
/// assert_eq!(done.text, "Hi");
/// # Ok::<(), svir::Error>(())
/// ```
#[derive(Debug)]
pub struct Decoder {
    mode: Mode,
    limits: Limits,
    think: Option<ThinkSplitter>,
    framer: Framer,
    state: State,
    started: Instant,
    first_token: Option<Duration>,
    last_token: Option<Duration>,
    /// `response.created` arrived.
    opened: bool,
    /// How many items have been added: the output index the next one has.
    items: u64,
    /// The item streaming now. Items come one after another.
    item: Option<Item>,
    text: String,
    /// The answer came as text, which a refusal may not join.
    answered: bool,
    /// The answer came as a refusal: the text is the refusal.
    refused: bool,
    reasoning: Vec<Reasoning>,
    /// Where in `reasoning` the text split out of `<think>` tags is, once there is any. Kept, not
    /// looked for: a piece may come after any number of other blocks.
    think_at: Option<usize>,
    calls: Vec<PartialCall>,
    /// The server called one of the calls incomplete.
    cut_call: bool,
    /// What lenient mode went on without.
    gaps: Gaps,
    parts: Vec<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Completed,
    Failed,
}

/// An output item as it streams.
#[derive(Debug)]
struct Item {
    index: u64,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Message {
        /// The content part streaming now: its index, what it is, and how many parts the answer
        /// had when it started, so that the parts after them are its own.
        content: Option<Content>,
        /// How many parts the answer had when the message started: with no more at its end, none
        /// of it streamed.
        first_part: usize,
    },
    Reasoning {
        id: String,
        summary: Vec<String>,
        text: Vec<String>,
        encrypted: Option<String>,
    },
    Call(PartialCall),
    /// An item type outside the protocol, skipped in lenient mode.
    Skipped,
}

#[derive(Debug)]
struct Content {
    index: u64,
    kind: ContentKind,
    first_part: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentKind {
    Text,
    Refusal,
    /// A content part type outside the protocol, skipped in lenient mode.
    Skipped,
}

/// How the response ended, once its last event came.
enum End {
    Completed,
    Incomplete,
}

impl Decoder {
    /// Creates a decoder in `mode`, with the default limits, splitting `<think>` tags in the
    /// text.
    ///
    /// [`Completion::timing`](crate::Completion::timing) counts from the moment the decoder is
    /// created: create it when the response starts.
    pub fn new(mode: Mode) -> Self {
        let limits = Limits::default();
        Self {
            mode,
            limits,
            think: Some(ThinkSplitter::default()),
            framer: Framer::named(mode, limits),
            state: State::Open,
            started: Instant::now(),
            first_token: None,
            last_token: None,
            opened: false,
            items: 0,
            item: None,
            text: String::new(),
            answered: false,
            refused: false,
            reasoning: Vec::new(),
            think_at: None,
            calls: Vec::new(),
            cut_call: false,
            gaps: Gaps::new(mode),
            parts: Vec::new(),
        }
    }

    /// Creates a decoder that treats anything unknown or inconsistent as an error, as
    /// [`Mode::Strict`] says, but for event types the API adds, which it skips.
    pub fn strict() -> Self {
        Self::new(Mode::Strict)
    }

    /// Creates a decoder that skips unknown input and tolerates inconsistent metadata, as
    /// [`Mode::Lenient`] says. It still enforces limits, truncation, and the consistency of
    /// items and tool calls.
    pub fn lenient() -> Self {
        Self::new(Mode::Lenient)
    }

    /// Sets the bounds on the response, [`Limits::default`] unless set. Call before the first
    /// [`push`](Self::push).
    ///
    /// ```
    /// use svir::openai::responses::Decoder;
    /// use svir::Limits;
    ///
    /// let decoder = Decoder::strict().limits(Limits::default().tool_calls(8));
    /// # let _ = decoder;
    /// ```
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self.framer = Framer::named(self.mode, limits);
        self
    }

    /// Sets what to do with `<think>` tags in the answer text, [`Think::Split`] unless set.
    /// Call before the first [`push`](Self::push).
    ///
    /// ```
    /// use svir::openai::responses::Decoder;
    /// use svir::Think;
    ///
    /// let decoder = Decoder::lenient().think(Think::Keep);
    /// # let _ = decoder;
    /// ```
    pub fn think(mut self, think: Think) -> Self {
        self.think = (think == Think::Split).then(ThinkSplitter::default);
        self
    }

    /// Returns whether the stream is over: completed, or failed.
    pub fn is_done(&self) -> bool {
        self.state != State::Open
    }

    /// Feeds the next bytes and returns what they complete, in order. A piece may end anywhere,
    /// inside an event or a character.
    ///
    /// At most one item is an error, and it is the last. After [`Event::Completed`] or an error,
    /// nothing more is returned.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Event, Error>> {
        let mut out = Vec::new();
        for &byte in bytes {
            if self.state != State::Open {
                break;
            }
            let step = match self.framer.byte(byte) {
                Ok(Some(frame)) if frame.error => Err(error_event(&frame.data)),
                Ok(Some(frame)) => self.event(&frame.data, &mut out),
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = step {
                self.state = State::Failed;
                out.push(Err(error));
            }
        }
        out
    }

    /// Ends the input.
    ///
    /// # Errors
    ///
    /// Fails with [`ErrorKind::TruncatedStream`] for a stream that has not completed. One that
    /// completed, or already failed through [`push`](Self::push), has nothing more to report.
    pub fn finish(self) -> Result<(), Error> {
        match self.state {
            State::Open => Err(Error::new(ErrorKind::TruncatedStream)
                .with_detail("the stream ended before the response did")),
            State::Completed | State::Failed => Ok(()),
        }
    }

    fn is_strict(&self) -> bool {
        self.mode == Mode::Strict
    }

    fn event(&mut self, data: &[u8], out: &mut Vec<Result<Event, Error>>) -> Result<(), Error> {
        let text = match sse::text(data) {
            Ok(text) => Cow::Borrowed(text),
            Err(error) => {
                self.gaps.pass(error)?;
                String::from_utf8_lossy(data)
            }
        };
        let event = match sse::object(&text) {
            Ok(event) => event,
            Err(error) => return self.gaps.pass(error),
        };

        // An event contributes all of its events or, on an error, none.
        let mut events = Vec::new();
        self.dispatch(event, &mut events)?;
        check_parts(&self.parts)?;
        out.extend(events.into_iter().map(Ok));
        Ok(())
    }

    fn dispatch(
        &mut self,
        event: Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let Some(kind) = event.get(TYPE).and_then(Value::as_str) else {
            return self.gaps.pass(protocol("an event has no type"));
        };

        match kind {
            "response.created" => self.created(),
            "response.output_item.added" => self.item_added(&event, events),
            "response.output_item.done" => self.item_done(&event, events),
            "response.content_part.added" => self.content_added(&event, events),
            "response.content_part.done" => self.content_done(&event, events),
            "response.output_text.delta" => self.message_delta(&event, ContentKind::Text, events),
            "response.refusal.delta" => self.message_delta(&event, ContentKind::Refusal, events),
            "response.reasoning_summary_text.delta" => {
                self.reasoning_delta(&event, SUMMARY_INDEX, events)
            }
            "response.reasoning_text.delta" => self.reasoning_delta(&event, CONTENT_INDEX, events),
            "response.function_call_arguments.delta" => self.arguments_delta(&event, events),
            "response.completed" => self.completed(&event, events),
            "response.incomplete" => self.done(&event, End::Incomplete, events),
            "response.failed" => Err(failed(event.get(RESPONSE))),
            ERROR => Err(wrapped_error(event)),
            // The lifecycle events between, the `.done` events whose content arrived in deltas,
            // and the event types the API adds (D61).
            _ => Ok(()),
        }
    }

    /// The answer has begun with `response.created`. Strict mode reads nothing of it before.
    fn require_start(&self) -> Result<(), Error> {
        if !self.opened && self.is_strict() {
            return Err(protocol("the answer before response.created"));
        }
        Ok(())
    }

    fn created(&mut self) -> Result<(), Error> {
        if self.opened && self.is_strict() {
            return Err(protocol("a second response.created"));
        }

        self.opened = true;
        Ok(())
    }

    fn item_added(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        self.require_start()?;
        let index = output_index(event)?;

        if self.item.is_some() {
            return Err(protocol("an item added before the one before it was done"));
        }
        if index != self.items {
            return Err(protocol("an output index out of order"));
        }

        self.items += 1;

        let Some(Value::Object(item)) = event.get(ITEM) else {
            return Err(protocol("an item event without its item"));
        };

        let string = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();

        let kind = match item.get(TYPE).and_then(Value::as_str) {
            Some(MESSAGE) => Kind::Message {
                content: None,
                first_part: self.parts.len(),
            },
            Some(REASONING) => Kind::Reasoning {
                id: string(ID).to_owned(),
                summary: Vec::new(),
                text: Vec::new(),
                encrypted: None,
            },
            Some(FUNCTION_CALL) => {
                if self.calls.len() >= self.limits.tool_calls {
                    return Err(over_call_limit());
                }

                let call = PartialCall {
                    id: string(CALL_ID).to_owned(),
                    name: string(NAME).to_owned(),
                    arguments: String::new(),
                };
                let mut delta = ToolCallDelta::new(self.calls.len(), "");
                delta.id = Some(call.id.clone()).filter(|id| !id.is_empty());
                delta.name = Some(call.name.clone()).filter(|name| !name.is_empty());
                if delta.id.is_some() || delta.name.is_some() {
                    events.push(Event::ToolCallDelta(delta));
                }

                Kind::Call(call)
            }
            _ if self.is_strict() => {
                return Err(unsupported("an output item type outside the protocol"));
            }
            _ => Kind::Skipped,
        };

        self.item = Some(Item { index, kind });
        Ok(())
    }

    fn item_done(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        self.require_start()?;
        let index = output_index(event)?;
        match self.item.take() {
            Some(item) if item.index == index => {
                let done = event.get(ITEM).and_then(Value::as_object);
                self.close(item.kind, done, events)
            }
            _ => Err(protocol("a done for an item that is not open")),
        }
    }

    /// The item open now, if it has `index`.
    fn open_item(&mut self, event: &Map<String, Value>) -> Result<&mut Kind, Error> {
        self.require_start()?;
        let index = output_index(event)?;

        self.item
            .as_mut()
            .filter(|item| item.index == index)
            .map(|item| &mut item.kind)
            .ok_or_else(|| protocol("a delta for an item that is not open"))
    }

    fn content_added(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let strict = self.is_strict();
        let part = event
            .get(PART)
            .and_then(|part| part.get(TYPE))
            .and_then(Value::as_str);

        let kind = match (self.open_item(event)?, part) {
            (Kind::Skipped, _) => return Ok(()),
            (Kind::Reasoning { .. }, Some(REASONING_TEXT)) => return Ok(()),
            (Kind::Message { .. }, Some(OUTPUT_TEXT)) => ContentKind::Text,
            (Kind::Message { .. }, Some(REFUSAL)) => ContentKind::Refusal,
            (Kind::Call(_), _) => return Err(wrong_type()),
            _ if strict => return Err(foreign_part()),
            (Kind::Message { .. }, _) => ContentKind::Skipped,
            _ => return Ok(()),
        };

        let index = content_index(event)?;
        self.start_content(index, kind, events)
    }

    fn content_done(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let index = content_index(event)?;
        let open = match self.open_item(event)? {
            Kind::Message { content, .. } => {
                content.as_ref().is_some_and(|open| open.index == index)
            }
            _ => false,
        };
        if open {
            self.end_content(events);
        }
        Ok(())
    }

    /// Starts content part `index` of the open message, as `kind`, ending the one before.
    fn start_content(
        &mut self,
        index: u64,
        kind: ContentKind,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        self.end_content(events);

        let first_part = self.parts.len();
        if let Some(Item {
            kind: Kind::Message { content, .. },
            ..
        }) = self.item.as_mut()
        {
            *content = Some(Content {
                index,
                kind,
                first_part,
            });
        }
        Ok(())
    }

    /// Ends the content part streaming now, if there is one.
    fn end_content(&mut self, events: &mut Vec<Event>) {
        if let Some(Item {
            kind: Kind::Message { content, .. },
            ..
        }) = self.item.as_mut()
        {
            let ended = content.take();
            self.ended(ended, events);
        }
    }

    /// A content part has ended: a marker held back at the end of its text is text.
    fn ended(&mut self, content: Option<Content>, events: &mut Vec<Event>) {
        let Some(content) = content.filter(|content| content.kind == ContentKind::Text) else {
            return;
        };

        if let Some((reasoning, tail)) = self.think.as_mut().and_then(ThinkSplitter::flush) {
            self.split_piece(reasoning, tail, content.first_part, events);
        }
    }

    /// A piece of text or of a refusal, for content part `content_index` of the open message.
    fn message_delta(
        &mut self,
        event: &Map<String, Value>,
        kind: ContentKind,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let index = content_index(event)?;
        let piece = delta(event)?;

        let current = match self.open_item(event)? {
            Kind::Skipped => return Ok(()),
            Kind::Message { content, .. } => content
                .as_ref()
                .filter(|content| content.index == index)
                .map(|content| (content.kind, content.first_part)),
            _ => return Err(wrong_type()),
        };

        // A part whose start was not announced starts with its first delta.
        let first_part = match current {
            Some((ContentKind::Skipped, _)) => return Ok(()),
            Some((current, first)) if current == kind => first,
            Some(_) => return Err(wrong_type()),
            None => {
                self.start_content(index, kind, events)?;
                self.parts.len()
            }
        };

        self.message_piece(kind, piece, first_part, events)
    }

    /// A piece of text or of a refusal, for the content part whose parts start at `first_part`.
    fn message_piece(
        &mut self,
        kind: ContentKind,
        piece: &str,
        first_part: usize,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        if piece.is_empty() {
            return Ok(());
        }

        // The answer is text or a refusal; a server that sends both contradicts itself.
        match kind {
            ContentKind::Refusal => self.refused = true,
            _ => self.answered = true,
        }
        if self.answered && self.refused {
            return Err(protocol("an answer that is both text and a refusal"));
        }

        match (kind, self.think.as_mut()) {
            (ContentKind::Text, Some(splitter)) => {
                for (reasoning, piece) in splitter.push(piece) {
                    self.split_piece(reasoning, piece, first_part, events);
                }
            }
            _ => self.split_piece(false, piece.to_owned(), first_part, events),
        }
        Ok(())
    }

    /// A piece of a reasoning item's summary part or text part, by the index `key` names.
    fn reasoning_delta(
        &mut self,
        event: &Map<String, Value>,
        key: &str,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let at = index(event, key)?;
        let piece = delta(event)?;

        let kept = match self.open_item(event)? {
            Kind::Skipped => return Ok(()),
            Kind::Reasoning { summary, .. } if key == SUMMARY_INDEX => summary,
            Kind::Reasoning { text, .. } => text,
            _ => return Err(wrong_type()),
        };

        // Parts come in order: a piece is for a part begun already, or begins the next one. The
        // index is the server's, so nothing is kept for it until it is known to be that.
        let at = match usize::try_from(at) {
            Ok(at) if at < kept.len() => at,
            Ok(at) if at == kept.len() => {
                kept.push(String::new());
                at
            }
            _ => return Err(protocol("a part index out of order")),
        };
        if piece.is_empty() {
            return Ok(());
        }

        // The blank line that joins two parts comes with the first piece of the second, so the
        // live pieces add up to the text kept.
        let shown = if at > 0 && kept[at].is_empty() {
            format!("{PARAGRAPH}{piece}")
        } else {
            piece.to_owned()
        };
        kept[at].push_str(piece);

        self.visible();
        events.push(Event::Reasoning(Reasoning::new(
            ReasoningSource::Encrypted,
            shown,
        )));
        Ok(())
    }

    fn arguments_delta(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let piece = delta(event)?;
        let index = self.calls.len();

        match self.open_item(event)? {
            Kind::Skipped => {}
            Kind::Call(call) => {
                call.arguments.push_str(piece);
                if !piece.is_empty() {
                    events.push(Event::ToolCallDelta(ToolCallDelta::new(index, piece)));
                }
            }
            _ => return Err(wrong_type()),
        }
        Ok(())
    }

    /// The content of a message none of which streamed, from the finished item.
    fn finished_message(
        &mut self,
        done: Option<&Map<String, Value>>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let content = done
            .and_then(|done| done.get(CONTENT))
            .and_then(Value::as_array);

        for (index, part) in (0..).zip(content.into_iter().flatten()) {
            let (kind, key) = match part.get(TYPE).and_then(Value::as_str) {
                Some(OUTPUT_TEXT) => (ContentKind::Text, TEXT),
                Some(REFUSAL) => (ContentKind::Refusal, REFUSAL),
                _ if self.is_strict() => return Err(foreign_part()),
                _ => continue,
            };
            let text = part.get(key).and_then(Value::as_str).unwrap_or_default();
            let first_part = self.parts.len();

            self.message_piece(kind, text, first_part, events)?;
            self.ended(
                Some(Content {
                    index,
                    kind,
                    first_part,
                }),
                events,
            );
        }
        Ok(())
    }

    /// Ends an item: what it was goes into the answer. `done` is the finished item, when the
    /// server sent it: what did not stream is read from it, and it may not contradict a call that
    /// did.
    fn close(
        &mut self,
        kind: Kind,
        done: Option<&Map<String, Value>>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let string = |key: &str| {
            done.and_then(|done| done.get(key))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        };

        match kind {
            Kind::Message {
                content,
                first_part,
            } => {
                self.ended(content, events);
                if self.parts.len() == first_part {
                    self.finished_message(done, events)?;
                }
            }
            Kind::Reasoning {
                id,
                mut summary,
                mut text,
                encrypted,
            } => {
                if summary.iter().all(String::is_empty) {
                    summary = texts(done, SUMMARY);
                }
                if text.iter().all(String::is_empty) {
                    text = texts(done, CONTENT);
                }

                let shown = if summary.iter().any(|part| !part.is_empty()) {
                    summary
                } else {
                    text
                };
                let mut reasoning =
                    Reasoning::new(ReasoningSource::Encrypted, shown.join(PARAGRAPH));
                reasoning.signature = string(ENCRYPTED_CONTENT).map(str::to_owned).or(encrypted);
                reasoning.id = string(ID)
                    .map(str::to_owned)
                    .or(Some(id).filter(|id| !id.is_empty()));

                self.reasoning.push(reasoning.clone());
                self.parts.push(Part::Reasoning(reasoning));
            }
            Kind::Call(mut call) => {
                for (kept, key) in [
                    (&mut call.arguments, ARGUMENTS),
                    (&mut call.id, CALL_ID),
                    (&mut call.name, NAME),
                ] {
                    let Some(finished) = string(key) else {
                        continue;
                    };

                    if kept.is_empty() {
                        kept.push_str(finished);
                    } else if kept != finished
                        && !(key == ARGUMENTS && self.same_json(kept, finished))
                    {
                        return Err(protocol("a finished call that contradicts what streamed"));
                    }
                }

                let status = done.and_then(|done| done.get(STATUS));
                self.cut_call |= status.and_then(Value::as_str) == Some(INCOMPLETE);

                self.parts.push(Part::ToolCall(ToolCall::new(
                    call.id.clone(),
                    call.name.clone(),
                    call.arguments.clone(),
                )));
                self.calls.push(call);
            }
            Kind::Skipped => {}
        }
        Ok(())
    }

    /// Whether `streamed` and `finished` are the same JSON, written differently: a server may write
    /// the finished arguments anew. Read as JSON, a text takes many times its size, and `finished`
    /// came within one event: a longer `streamed` is not read.
    fn same_json(&self, streamed: &str, finished: &str) -> bool {
        let json = |text: &str| serde_json::from_str::<Value>(text).ok();

        streamed.len() <= self.limits.event_bytes
            && json(finished).is_some_and(|finished| json(streamed) == Some(finished))
    }

    /// A piece of text, or of reasoning split out of it, from the content part whose parts start
    /// at `first`: it joins that part's last part when that part is the same kind.
    fn split_piece(
        &mut self,
        reasoning: bool,
        piece: String,
        first: usize,
        events: &mut Vec<Event>,
    ) {
        if piece.is_empty() {
            return;
        }

        self.visible();
        let own = self.parts.len() > first;
        let last = self.parts.last_mut().filter(|_| own);

        if reasoning {
            match last {
                Some(Part::Reasoning(kept)) if kept.source == ReasoningSource::Think => {
                    kept.text.push_str(&piece);
                }
                _ => self.parts.push(Part::Reasoning(Reasoning::new(
                    ReasoningSource::Think,
                    piece.clone(),
                ))),
            }

            let kept = &mut self.reasoning;
            let at = *self.think_at.get_or_insert_with(|| {
                kept.push(Reasoning::new(ReasoningSource::Think, ""));
                kept.len() - 1
            });
            self.reasoning[at].text.push_str(&piece);

            events.push(Event::Reasoning(Reasoning::new(
                ReasoningSource::Think,
                piece,
            )));
        } else {
            match last {
                Some(Part::Text(kept)) => kept.push_str(&piece),
                _ => self.parts.push(Part::Text(piece.clone())),
            }
            self.text.push_str(&piece);
            events.push(Event::Text(piece));
        }
    }

    fn visible(&mut self) {
        let now = self.started.elapsed();
        self.first_token.get_or_insert(now);
        self.last_token = Some(now);
    }

    /// A `response.completed`, which the response in it may contradict: it has the status of its
    /// own that `response.incomplete` and `response.failed` would have, and that is what counts.
    /// Otherwise calls that were cut short would be handed out to run (D47).
    fn completed(
        &mut self,
        event: &Map<String, Value>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let response = event.get(RESPONSE);
        let status = response
            .and_then(|response| response.get(STATUS))
            .and_then(Value::as_str);

        if reported_error(response).is_some() || matches!(status, Some("failed" | "cancelled")) {
            return Err(failed(response));
        }

        let cut = status == Some(INCOMPLETE)
            || response
                .and_then(|response| response.pointer(INCOMPLETE_REASON))
                .is_some_and(|reason| !reason.is_null());

        self.done(
            event,
            if cut { End::Incomplete } else { End::Completed },
            events,
        )
    }

    fn done(
        &mut self,
        event: &Map<String, Value>,
        end: End,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        self.require_start()?;
        let response = event.get(RESPONSE);
        let finish = match end {
            End::Completed => FinishReason::Stop,
            End::Incomplete => {
                match response
                    .and_then(|response| response.pointer(INCOMPLETE_REASON))
                    .and_then(Value::as_str)
                {
                    Some("max_output_tokens") => FinishReason::Length,
                    Some("content_filter") => FinishReason::ContentFilter,
                    _ => return Err(unsupported("a reason to stop outside the protocol")),
                }
            }
        };

        // The answer may stop short inside an item, which is never done then.
        if let Some(item) = self.item.take() {
            if !matches!(finish, FinishReason::Length | FinishReason::ContentFilter) {
                return Err(protocol("an item was still open when the response ended"));
            }
            self.close(item.kind, None, events)?;
        }

        // A refusal is the answer however the model stopped, unless a filter stopped it (D42).
        let finish = match finish {
            FinishReason::Stop | FinishReason::Length if self.refused => FinishReason::Refusal,
            finish => finish,
        };
        if finish == FinishReason::Stop && self.cut_call {
            return Err(protocol("an incomplete call in a complete response"));
        }

        let calls = std::mem::take(&mut self.calls);
        let (finish, calls, cut_calls) = settle(finish, self.refused, self.gaps.take(), calls)?;
        if !cut_calls.is_empty() {
            // Calls the output limit cut off are not part of the answer that goes back (D47).
            self.parts.retain(|part| !matches!(part, Part::ToolCall(_)));
        }

        let mut done = Completion::new(finish);
        done.text = std::mem::take(&mut self.text);
        done.reasoning = std::mem::take(&mut self.reasoning);
        done.calls = calls;
        done.cut_calls = cut_calls;
        done.parts = std::mem::take(&mut self.parts);
        done.usage = response
            .and_then(|response| response.get("usage"))
            .and_then(usage);
        done.timing = self
            .first_token
            .zip(self.last_token)
            .map(|(first, last)| Timing::new(first, last));
        events.push(Event::Completed(done));

        self.state = State::Completed;
        Ok(())
    }
}

/// The error a response carries, if it has one: the field is null in one that did not fail.
fn reported_error(response: Option<&Value>) -> Option<&Value> {
    response
        .and_then(|response| response.get(ERROR))
        .filter(|error| !error.is_null())
}

/// The error for a response that failed.
fn failed(response: Option<&Value>) -> Error {
    match reported_error(response) {
        Some(error) => server_error(error),
        None => Error::new(ErrorKind::Server).with_detail("the response failed"),
    }
}

/// The usage the response reports: the input with what the cache served and stored in it, the
/// output with the reasoning in it, and their total.
fn usage(usage: &Value) -> Option<Usage> {
    let count = |pointer: &str| usage.pointer(pointer).and_then(Value::as_u64);

    let mut counted = Usage::new(count("/input_tokens")?, count("/output_tokens")?);
    counted.total = count("/total_tokens");
    counted.reasoning = count("/output_tokens_details/reasoning_tokens");
    counted.cache_read = count("/input_tokens_details/cached_tokens");
    counted.cache_write = count("/input_tokens_details/cache_write_tokens");

    Some(counted)
}

/// The texts of the parts a finished item lists under `key`.
fn texts(item: Option<&Map<String, Value>>, key: &str) -> Vec<String> {
    item.and_then(|item| item.get(key))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| part.get(TEXT).and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// The output index of an item event.
fn output_index(event: &Map<String, Value>) -> Result<u64, Error> {
    index(event, OUTPUT_INDEX)
}

/// The content index of a content event.
fn content_index(event: &Map<String, Value>) -> Result<u64, Error> {
    index(event, CONTENT_INDEX)
}

fn index(event: &Map<String, Value>, key: &str) -> Result<u64, Error> {
    event
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| protocol("an item event without its index"))
}

/// The piece a delta event carries.
fn delta(event: &Map<String, Value>) -> Result<&str, Error> {
    event
        .get(DELTA)
        .and_then(Value::as_str)
        .ok_or_else(|| protocol("a delta without its text"))
}

fn foreign_part() -> Error {
    unsupported("a content part type outside the protocol")
}

fn wrong_type() -> Error {
    protocol("a delta of the wrong type for its item")
}

fn protocol(detail: &'static str) -> Error {
    Error::new(ErrorKind::Protocol).with_detail(detail)
}

fn unsupported(detail: &'static str) -> Error {
    Error::new(ErrorKind::Unsupported).with_detail(detail)
}
