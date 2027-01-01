//! Names in the Responses JSON that the adapter reads or writes in more than one place.

// The objects of the stream.
pub(super) const RESPONSE: &str = "response";
pub(super) const ITEM: &str = "item";
pub(super) const OUTPUT_INDEX: &str = "output_index";
pub(super) const CONTENT_INDEX: &str = "content_index";
pub(super) const SUMMARY_INDEX: &str = "summary_index";
pub(super) const DELTA: &str = "delta";
pub(super) const PART: &str = "part";

// A response, and an output item.
pub(super) const STATUS: &str = "status";

// Output items, and their fields.
pub(super) const MESSAGE: &str = "message";
pub(super) const REASONING: &str = "reasoning";
pub(super) const FUNCTION_CALL: &str = "function_call";
pub(super) const ID: &str = "id";
pub(super) const CALL_ID: &str = "call_id";
pub(super) const NAME: &str = "name";
pub(super) const ARGUMENTS: &str = "arguments";
pub(super) const SUMMARY: &str = "summary";
pub(super) const CONTENT: &str = "content";
pub(super) const ENCRYPTED_CONTENT: &str = "encrypted_content";
pub(super) const TEXT: &str = "text";

// Content parts.
pub(super) const OUTPUT_TEXT: &str = "output_text";
pub(super) const REFUSAL: &str = "refusal";
pub(super) const REASONING_TEXT: &str = "reasoning_text";
