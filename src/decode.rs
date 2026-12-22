//! How a response is read: strictness, limits, and inline `<think>` tags.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{Error, ErrorKind, FinishReason, ToolCall, ToolCallDelta};

/// How strictly a response is read, set on the client builder or a decoder.
///
/// Lenient skips unknown input and tolerates inconsistent metadata, for a caller that prefers a
/// partial answer to an error. Neither mode relaxes limits, truncation, or tool-call
/// consistency, nor anything else that could make the answer or a call wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Mode {
    /// Anything unknown or inconsistent is an error: [`ErrorKind::Unsupported`] for input the
    /// wire API does not have, [`ErrorKind::Protocol`] for input that breaks it. The default.
    ///
    /// An event type the Messages or Responses API adds later is skipped even here, as those
    /// APIs ask of their clients.
    #[default]
    Strict,
    /// Unknown input is skipped and inconsistent metadata tolerated.
    Lenient,
}

/// What to do with `<think>...</think>` inside the answer text.
///
/// Servers without a reasoning parser put the model's reasoning there. Split by default, so it is
/// not shown as the answer. Reasoning split out of these tags is never sent back to the model.
/// A tag cut across two chunks is still found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Think {
    /// Route it to reasoning, with [`ReasoningSource::Think`](crate::ReasoningSource::Think).
    #[default]
    Split,
    /// Leave it in the text, as the server sent it.
    Keep,
}

/// Bounds on one response. They apply in every mode; reaching one is
/// [`ErrorKind::ResponseLimit`](crate::ErrorKind::ResponseLimit).
///
/// ```
/// use svir::Limits;
///
/// let limits = Limits::default().event_bytes(1024 * 1024).tool_calls(8);
/// assert_eq!(limits.wire_bytes, 64 * 1024 * 1024);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Limits {
    /// Bytes of the whole response, as they arrive: every event with its framing and metadata,
    /// a few hundred bytes a token. Default 64 MiB. The decoder keeps the answer, not these bytes.
    pub wire_bytes: usize,
    /// Bytes of one server-sent event. Default 256 KiB.
    pub event_bytes: usize,
    /// Tool calls in one answer. Default 64.
    pub tool_calls: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            wire_bytes: 64 * 1024 * 1024,
            event_bytes: 256 * 1024,
            tool_calls: 64,
        }
    }
}

impl Limits {
    /// Sets the bytes allowed for the whole response, as they arrive: 64 MiB by default.
    ///
    /// ```
    /// use svir::Limits;
    ///
    /// let limits = Limits::default().wire_bytes(8 * 1024 * 1024);
    /// assert_eq!(limits.wire_bytes, 8 * 1024 * 1024);
    /// ```
    pub fn wire_bytes(mut self, bytes: usize) -> Self {
        self.wire_bytes = bytes;
        self
    }

    /// Sets the bytes allowed for one server-sent event: 256 KiB by default. A server that
    /// sends a whole answer, or a large tool call, in one event needs more.
    ///
    /// ```
    /// use svir::Limits;
    ///
    /// let limits = Limits::default().event_bytes(1024 * 1024);
    /// assert_eq!(limits.event_bytes, 1024 * 1024);
    /// ```
    pub fn event_bytes(mut self, bytes: usize) -> Self {
        self.event_bytes = bytes;
        self
    }

    /// Sets the tool calls allowed in one answer: 64 by default.
    ///
    /// ```
    /// use svir::Limits;
    ///
    /// let limits = Limits::default().tool_calls(8);
    /// assert_eq!(limits.tool_calls, 8);
    /// ```
    pub fn tool_calls(mut self, calls: usize) -> Self {
        self.tool_calls = calls;
        self
    }
}

/// A tool call as it arrived: its ID, name, and arguments, each empty if it never came.
#[derive(Debug, Default)]
pub(crate) struct PartialCall {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) arguments: String,
}

/// The calls of an answer that finished for `finish`, in order, checked: the finish they make,
/// the calls to run, and the calls that are not to run, since the answer stopped short of them.
/// `refused` says the answer is a refusal that calls may not join (D42).
pub(crate) fn settle(
    finish: FinishReason,
    refused: bool,
    partial: Vec<PartialCall>,
) -> Result<(FinishReason, Vec<ToolCall>, Vec<ToolCallDelta>), Error> {
    // An early stop may have cut any call short, even before its ID or name arrived: none is
    // executable, and each is kept as far as it arrived (D47).
    let cut = !refused && stops_early(finish);
    let mut ids = HashSet::new();
    let mut calls = Vec::with_capacity(partial.len());
    let mut cut_calls = Vec::new();
    for (index, call) in partial.into_iter().enumerate() {
        if !cut && (call.id.is_empty() || call.name.is_empty()) {
            return Err(protocol("a tool call has no ID or no name"));
        }
        if !call.id.is_empty() && !ids.insert(call.id.clone()) {
            return Err(protocol("two tool calls share an ID"));
        }

        if cut {
            let mut delta = ToolCallDelta::new(index, call.arguments);
            delta.id = Some(call.id).filter(|id| !id.is_empty());
            delta.name = Some(call.name).filter(|name| !name.is_empty());
            cut_calls.push(delta);
        } else {
            calls.push(ToolCall::new(call.id, call.name, call.arguments));
        }
    }

    if refused && !calls.is_empty() {
        return Err(protocol("a refusal with tool calls"));
    }

    // An answer that is calls finishes with them, whatever the server said, as OpenAI and vLLM
    // finish a call of a named function with stop (D45).
    let finish = match finish {
        FinishReason::Stop if !calls.is_empty() => FinishReason::ToolCalls,
        finish => finish,
    };
    if !cut && (finish == FinishReason::ToolCalls) == calls.is_empty() {
        return Err(protocol("the finish reason does not match the tool calls"));
    }

    Ok((finish, calls, cut_calls))
}

/// Whether an answer that finished for `finish` may have stopped inside a call.
pub(crate) fn stops_early(finish: FinishReason) -> bool {
    matches!(
        finish,
        FinishReason::Length | FinishReason::Refusal | FinishReason::SchemaMismatch
    )
}

/// An answer with more tool calls than the limit allows.
pub(crate) fn over_call_limit() -> Error {
    Error::new(ErrorKind::ResponseLimit).with_detail("more tool calls than the tool-call limit")
}

fn protocol(detail: &'static str) -> Error {
    Error::new(ErrorKind::Protocol).with_detail(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_is_the_default_and_limits_match_the_documented_defaults() {
        assert_eq!(Mode::default(), Mode::Strict);
        assert_eq!(Think::default(), Think::Split);
        let limits = Limits::default();
        assert_eq!(
            (limits.wire_bytes, limits.event_bytes, limits.tool_calls),
            (67_108_864, 262_144, 64)
        );
        assert_eq!(Limits::default().tool_calls(1).tool_calls, 1);
    }
}
