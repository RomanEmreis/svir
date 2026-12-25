//! A request, encoded as a Responses body.

use serde::Serialize;
use serde_json::Value;

use crate::{
    Error, Image, Message, Part, Reasoning, ReasoningSource, Request, ResponseFormat, Role,
    ToolCall, ToolResult,
    body::{At, Body},
    encode::{
        self, Choice, FAILED_RESULT, Measure, Segments, Settings, effort_name, in_memory,
        media_type, not_for_model, not_for_tool, not_for_user,
    },
};

/// Encodes a [`Request`] as a Responses body.
///
/// The body carries `model`, `stream: true`, and `store: false`, and otherwise only what the
/// request sets. Each message part is a content part or an item of its own, in the order given; a
/// model message goes back as it came, its reasoning items included. Its exact length is known
/// before the first byte, and doubles as the estimate for context admission, with each image
/// counted as no more than [`image_tokens`](Self::image_tokens).
///
/// ```
/// use svir::openai::responses::Encoder;
/// use svir::Request;
///
/// let body = Encoder::new().encode(&Request::new("m").user("hi"))?;
/// let length = body.len();
/// let bytes = body.into_bytes()?;
///
/// assert_eq!(bytes.len() as u64, length);
/// assert_eq!(
///     bytes,
///     r#"{"model":"m","stream":true,"store":false,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}]}"#
/// );
/// # Ok::<(), svir::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Encoder {
    settings: Settings,
}

impl Encoder {
    /// Creates an encoder that sends what the request sets, and nothing else: no context size,
    /// the default block size.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how many bytes of an attachment are read at a time, rounded down to a multiple of 3
    /// and at least 3. The default, 48 KiB, suits everything but tests: the bytes of the body
    /// are the same whatever the block.
    ///
    /// ```
    /// use svir::openai::responses::Encoder;
    /// use svir::{Message, Request, TextFile};
    ///
    /// let request = Request::new("m").message(Message::user("Read this:").with(TextFile::text("a.txt", "abc")));
    /// let small = Encoder::new().block_bytes(3).encode(&request)?.into_bytes()?;
    /// let large = Encoder::new().encode(&request)?.into_bytes()?;
    /// assert_eq!(small, large);
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn block_bytes(mut self, bytes: usize) -> Self {
        self.settings.block_bytes(bytes);
        self
    }

    /// Sets the model's context size for admission: a request whose estimate plus `max_tokens`
    /// does not fit, or whose `max_tokens` is 0, is
    /// [`ErrorKind::ContextOverflow`](crate::ErrorKind::ContextOverflow) before anything is
    /// sent. The estimate is the body length in bytes, which never underestimates text, with
    /// each image's base64 counted as no more than [`image_tokens`](Self::image_tokens).
    ///
    /// ```
    /// use svir::openai::responses::Encoder;
    /// use svir::{ErrorKind, Request};
    ///
    /// let request = Request::new("m").max_tokens(4096).user("Name a river.");
    /// let error = Encoder::new().context_tokens(1024).encode(&request).unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::ContextOverflow);
    /// ```
    pub fn context_tokens(mut self, tokens: u64) -> Self {
        self.settings.context_tokens(tokens);
        self
    }

    /// Sets the most one image counts for in admission: its base64 length, but no more than
    /// this many tokens. 16384 by default. Without [`context_tokens`](Self::context_tokens) it
    /// has no effect.
    ///
    /// ```
    /// use svir::openai::responses::Encoder;
    ///
    /// let encoder = Encoder::new().context_tokens(200_000).image_tokens(1_600);
    /// # let _ = encoder;
    /// ```
    pub fn image_tokens(mut self, tokens: u64) -> Self {
        self.settings.image_tokens(tokens);
        self
    }

    /// Encodes `request` without I/O. Every attachment must be in memory; one held as a file
    /// path needs `encode_files` (feature `client`).
    ///
    /// # Errors
    ///
    /// Fails before anything is read with [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported)
    /// for a part its message's role cannot carry or a tool choice the request cannot meet,
    /// with [`ErrorKind::Attachment`](crate::ErrorKind::Attachment) for an attachment held as a
    /// file path or an image without a media type, and with
    /// [`ErrorKind::ContextOverflow`](crate::ErrorKind::ContextOverflow) for a request that does
    /// not fit the [`context_tokens`](Self::context_tokens) set.
    pub fn encode(&self, request: &Request) -> Result<Body, Error> {
        let head = head(request)?;

        self.build(request, &head, &mut in_memory)
    }

    /// Encodes `request`, first measuring the attachments held as file paths, as
    /// [`openai::chat::Encoder::encode_files`](crate::openai::chat::Encoder::encode_files)
    /// does.
    ///
    /// # Errors
    ///
    /// Fails as [`encode`](Self::encode) does, but for files, and with
    /// [`ErrorKind::Attachment`](crate::ErrorKind::Attachment) for a file that cannot be read,
    /// or a text file that is not UTF-8.
    ///
    /// ```no_run
    /// use svir::openai::responses::Encoder;
    /// use svir::{Image, Message, Request};
    ///
    /// # async fn run() -> Result<(), svir::Error> {
    /// let request = Request::new("m")
    ///     .message(Message::user("What is this?").with(Image::path("photo.jpg")));
    /// let body = Encoder::new().encode_files(&request).await?;
    /// println!("{} bytes", body.len());
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "client")]
    pub async fn encode_files(&self, request: &Request) -> Result<Body, Error> {
        // A request the API cannot take fails before any file is read.
        let head = head(request)?;
        let mut measured =
            encode::measure_files(encode::attachments(request), self.settings.block()).await?;

        self.build(request, &head, &mut encode::measured_before(&mut measured))
    }

    fn build(
        &self,
        request: &Request,
        head: &Head<'_>,
        measure: &mut Measure<'_>,
    ) -> Result<Body, Error> {
        let mut out = Segments::default();

        // `{"model":...,"stream":true,"store":false` -- the object, left open for `input`.
        out.open_object(head)?;
        out.raw(br#","input":["#);

        let mut items = Items::default();
        for (index, message) in request.messages.iter().enumerate() {
            match message.role {
                Role::User => input("user", index, message, &mut items, &mut out, measure)?,
                Role::System => {
                    encode::only_text(message)?;
                    input("system", index, message, &mut items, &mut out, measure)?;
                }
                Role::Assistant => assistant(message, &mut items, &mut out)?,
                Role::Tool => tool(message, &mut items, &mut out)?,
            }
        }
        out.raw(b"]}");

        self.settings.body(out, request.max_tokens)
    }
}

/// Everything before `input`, once the request is known to be one the API can take.
fn head(request: &Request) -> Result<Head<'_>, Error> {
    let format = match &request.response_format {
        ResponseFormat::Text => None,
        ResponseFormat::Json => Some(WireFormat::JsonObject),
        ResponseFormat::Schema(schema) => Some(WireFormat::JsonSchema {
            name: &schema.name,
            schema: &schema.schema,
            strict: schema.strict,
        }),
    };

    let tool_choice = encode::tool_choice(request)?.map(|choice| match choice {
        Choice::None => WireToolChoice::Mode("none"),
        Choice::Required => WireToolChoice::Mode("required"),
        Choice::Tool(name) => WireToolChoice::Function {
            kind: FUNCTION,
            name,
        },
    });

    Ok(Head {
        model: &request.model,
        stream: true,
        store: false,
        instructions: request.system.as_deref(),
        max_output_tokens: request.max_tokens,
        temperature: request.temperature,
        // The effort alone: a summary is not asked for (D60).
        reasoning: request.reasoning.map(|effort| WireReasoning {
            effort: effort_name(effort),
        }),
        text: format.map(|format| WireText { format }),
        tools: request
            .tools
            .iter()
            .map(|tool| WireTool {
                kind: FUNCTION,
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.input_schema,
                strict: tool.strict,
            })
            .collect(),
        tool_choice,
    })
}

/// The type of a function tool and of a choice of one.
const FUNCTION: &str = "function";

/// The items of `input` as they are written, each after a comma but the first.
#[derive(Default)]
struct Items {
    written: bool,
}

impl Items {
    /// Starts an item.
    fn next(&mut self, out: &mut Segments) {
        if std::mem::replace(&mut self.written, true) {
            out.raw(b",");
        }
    }
}

/// A user or system message, the one at `index`: one item whose content is its parts, in order.
/// Empty text is left out, and a message that leaves nothing writes no item.
fn input(
    role: &str,
    index: usize,
    message: &Message,
    items: &mut Items,
    out: &mut Segments,
    measure: &mut Measure<'_>,
) -> Result<(), Error> {
    let mut writes = false;
    for part in &message.parts {
        match part {
            Part::Text(text) => writes |= !text.is_empty(),
            Part::File(_) | Part::Image(_) => writes = true,
            _ => return Err(not_for_user()),
        }
    }
    if !writes {
        return Ok(());
    }

    items.next(out);
    out.raw(br#"{"type":"message","role":"#);
    out.string(role);
    out.raw(br#","content":["#);

    let mut first = true;
    for (part, piece) in message.parts.iter().enumerate() {
        if matches!(piece, Part::Text(text) if text.is_empty()) {
            continue;
        }
        if !std::mem::take(&mut first) {
            out.raw(b",");
        }

        let at = At {
            message: index,
            part,
        };
        match piece {
            Part::Text(text) => {
                out.raw(br#"{"type":"input_text","text":"#);
                out.string(text);
                out.raw(b"}");
            }
            Part::File(file) => {
                out.raw(br#"{"type":"input_text","text":""#);
                out.file(file, at, measure)?;
                out.raw(br#""}"#);
            }
            Part::Image(image) => image_part(image, at, out, measure)?,
            // Every other part was refused above.
            _ => {}
        }
    }
    out.raw(b"]}");

    Ok(())
}

/// A model message, as it came: text, reasoning items, and tool calls, each an item, in order.
fn assistant(message: &Message, items: &mut Items, out: &mut Segments) -> Result<(), Error> {
    for part in &message.parts {
        match part {
            Part::Text(text) if text.is_empty() => {}
            Part::Text(text) => {
                items.next(out);
                out.raw(br#"{"type":"message","role":"assistant","content":"#);
                out.string(text);
                out.raw(b"}");
            }
            // Only the API's own reasoning goes back to it, whatever the request says (D59).
            Part::Reasoning(reasoning) if reasoning.source == ReasoningSource::Encrypted => {
                items.next(out);
                reasoning_item(reasoning, out);
            }
            Part::Reasoning(_) => {}
            Part::ToolCall(call) => {
                items.next(out);
                call_item(call, out);
            }
            _ => return Err(not_for_model()),
        }
    }
    Ok(())
}

/// A tool message: an output item per result.
fn tool(message: &Message, items: &mut Items, out: &mut Segments) -> Result<(), Error> {
    for part in &message.parts {
        let Part::ToolResult(result) = part else {
            return Err(not_for_tool());
        };
        items.next(out);
        result_item(result, out);
    }
    Ok(())
}

fn image_part(
    image: &Image,
    at: At,
    out: &mut Segments,
    measure: &mut Measure<'_>,
) -> Result<(), Error> {
    let media_type = media_type(image, at)?;

    out.raw(br#"{"type":"input_image","image_url":"data:"#);
    out.escaped(media_type.as_bytes());
    out.raw(b";base64,");
    out.image(&image.source, at, measure)?;
    out.raw(br#""}"#);

    Ok(())
}

/// A reasoning item: with its encrypted content and its summary as one part, or, from a server
/// that returns the reasoning in the clear, with its text as content and an empty summary (D59).
fn reasoning_item(reasoning: &Reasoning, out: &mut Segments) {
    out.raw(br#"{"type":"reasoning""#);
    if let Some(id) = &reasoning.id {
        out.raw(br#","id":"#);
        out.string(id);
    }

    match &reasoning.signature {
        Some(encrypted) => {
            out.raw(br#","summary":["#);
            if !reasoning.text.is_empty() {
                out.raw(br#"{"type":"summary_text","text":"#);
                out.string(&reasoning.text);
                out.raw(b"}");
            }
            out.raw(br#"],"encrypted_content":"#);
            out.string(encrypted);
        }
        None => {
            out.raw(br#","summary":[]"#);
            if !reasoning.text.is_empty() {
                out.raw(br#","content":[{"type":"reasoning_text","text":"#);
                out.string(&reasoning.text);
                out.raw(b"}]");
            }
        }
    }
    out.raw(b"}");
}

fn call_item(call: &ToolCall, out: &mut Segments) {
    out.raw(br#"{"type":"function_call","call_id":"#);
    out.string(&call.id);
    out.raw(br#","name":"#);
    out.string(&call.name);
    out.raw(br#","arguments":"#);
    out.string(&call.arguments);
    out.raw(b"}");
}

fn result_item(result: &ToolResult, out: &mut Segments) {
    out.raw(br#"{"type":"function_call_output","call_id":"#);
    out.string(&result.call_id);
    // The API has no field for a failure; it is told in the text (D37).
    out.raw(br#","output":""#);
    if result.is_error {
        out.escaped(FAILED_RESULT);
    }
    out.escaped(result.content.as_bytes());
    out.raw(br#""}"#);
}

#[derive(Serialize)]
struct Head<'a> {
    model: &'a str,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<WireReasoning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<WireText<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<WireToolChoice<'a>>,
}

#[derive(Serialize)]
struct WireReasoning {
    effort: &'static str,
}

#[derive(Serialize)]
struct WireText<'a> {
    format: WireFormat<'a>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireFormat<'a> {
    JsonObject,
    JsonSchema {
        name: &'a str,
        schema: &'a Value,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        strict: bool,
    },
}

#[derive(Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
    /// Always sent: left out, the API makes the schema strict where it can (D66).
    strict: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
enum WireToolChoice<'a> {
    /// `none` or `required`.
    Mode(&'static str),
    /// One tool, by name.
    Function {
        #[serde(rename = "type")]
        kind: &'static str,
        name: &'a str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    #[test]
    fn a_file_path_needs_the_measuring_encoder() {
        let request = Request::new("m").message(Message::user("").with(Image::path("a.png")));
        assert_eq!(
            Encoder::new().encode(&request).unwrap_err().kind(),
            ErrorKind::Attachment
        );
    }

    #[test]
    fn a_tool_result_in_a_user_message_is_refused() {
        let request =
            Request::new("m").message(Message::user("hi").with(ToolResult::new("call_1", "ok")));
        assert_eq!(
            Encoder::new().encode(&request).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
}
