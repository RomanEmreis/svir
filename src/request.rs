//! A request: the model, the conversation, the tools, and how to answer.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Completion, Message, Tool, ToolChoice, ToolResult, Toolbox};

/// How much the model should reason before answering, set with [`Request::reasoning`].
///
/// Each wire API maps it explicitly:
///
/// - Chat Completions sends `reasoning_effort`, and the Responses API `reasoning.effort`, by the
///   level's name in lowercase, with `Off` as `none`.
/// - The Messages API turns adaptive thinking on at that `output_config.effort`, and off for
///   `Off`. It has no `Minimal` level: a request with it fails with
///   [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) before it is sent.
///
/// Which levels a model takes is the model's: a level is sent as set, and a server that does not
/// take it may reject the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Effort {
    /// No reasoning.
    Off,
    /// Hardly any.
    Minimal,
    /// A little.
    Low,
    /// Some.
    Medium,
    /// A lot.
    High,
    /// More than a lot: between `High` and `Max`.
    #[serde(rename = "xhigh")]
    XHigh,
    /// As much as the model offers.
    Max,
}

/// How long the server is asked to keep a prompt in its cache, set with [`Request::cache`],
/// [`Request::cache_system`], and [`Message::cache`].
///
/// Only the Messages API needs asking, and only it is asked. The OpenAI APIs and local servers
/// cache on their own, and a request to them is the same with a mark or without. What the cache
/// gave is in [`Usage::cache_read`](crate::Usage::cache_read) and
/// [`Usage::cache_write`](crate::Usage::cache_write).
///
/// Writing to the cache costs more than plain input, and more for the longer lifetime; reading
/// from it costs far less. A prompt shorter than the model's minimum is not cached, and nothing
/// says so but the usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Cache {
    /// The API's own default: 5 minutes from the last use.
    Short,
    /// An hour from the last use. A prompt that has both lifetimes must have the long ones
    /// first.
    Long,
}

/// The shape of the answer's text, set with [`Request::response_format`].
///
/// Each wire API maps it explicitly: Chat Completions sends `response_format`, the Responses API
/// `text.format`, and the Messages API `output_config.format`, which takes a schema only: `Json`
/// fails there with [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported). `Text` is every
/// server's default and is not sent.
///
/// The answer is not checked against it when it arrives; [`Completion::parse`] reads it into a
/// type.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResponseFormat {
    /// Text of any shape. The default.
    #[default]
    Text,
    /// A JSON object of any shape. Most APIs also want the prompt to ask for JSON.
    Json,
    /// JSON that matches a schema.
    Schema(Schema),
}

impl ResponseFormat {
    pub(crate) fn is_text(&self) -> bool {
        matches!(self, Self::Text)
    }
}

impl From<Schema> for ResponseFormat {
    fn from(schema: Schema) -> Self {
        Self::Schema(schema)
    }
}

/// A JSON Schema for the answer, with a name for it.
///
/// ```
/// use serde_json::json;
/// use svir::{Request, Schema};
///
/// let weather = json!({
///     "type": "object",
///     "properties": {"city": {"type": "string"}, "celsius": {"type": "number"}},
///     "required": ["city", "celsius"],
///     "additionalProperties": false
/// });
/// let request = Request::new("m")
///     .response_format(Schema::new("weather", weather).strict(true))
///     .user("The weather in Oslo, please.");
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Schema {
    /// The schema's name. Some APIs require one, of ASCII letters, digits, `_`, and `-`.
    pub name: String,
    /// The JSON Schema the answer must match.
    pub schema: Value,
    /// Whether the server must keep to the schema exactly. Off by default, and sent only when on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict: bool,
}

impl Schema {
    /// Creates a schema named `name`, not strict.
    pub fn new(name: impl Into<String>, schema: Value) -> Self {
        Self {
            name: name.into(),
            schema,
            strict: false,
        }
    }

    /// Creates the schema of `T`, named after it, with its doc comments as descriptions
    /// (feature `schemars`). Not strict.
    ///
    /// ```
    /// use schemars::JsonSchema;
    /// use svir::{Request, Schema};
    ///
    /// /// The weather in a city.
    /// #[derive(JsonSchema)]
    /// struct Weather {
    ///     city: String,
    ///     celsius: f64,
    /// }
    ///
    /// let schema = Schema::of::<Weather>();
    /// assert_eq!(schema.name, "Weather");
    /// assert_eq!(schema.schema["description"], "The weather in a city.");
    ///
    /// let request = Request::new("m").response_format(schema).user("The weather in Oslo?");
    /// ```
    #[cfg(feature = "schemars")]
    pub fn of<T: schemars::JsonSchema>() -> Self {
        Self::new(T::schema_name(), crate::tool::schema_of::<T>())
    }

    /// Asks the server to keep to the schema exactly, or not (the default).
    ///
    /// OpenAI and Azure OpenAI guarantee an answer that matches only in strict mode, and accept
    /// a schema for it only when every object lists all of its properties as required and sets
    /// `additionalProperties` to `false`; a schema derived from a type may need attributes for
    /// that. Local servers keep to the schema by constrained sampling, strict or not. The
    /// Messages API has no strict mode and sends no such flag.
    ///
    /// ```
    /// use serde_json::json;
    /// use svir::Schema;
    ///
    /// let schema = Schema::new("city", json!({"type": "string"})).strict(true);
    /// assert!(schema.strict);
    /// ```
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}

/// A request to a model.
///
/// Built with [`Request::new`] and the methods below; the fields are public for reading, for
/// example by a layer.
///
/// Its serde form, as that of [`Message`], is for what the application stores itself: a request
/// read from JSON sent by someone else can carry a system prompt, and attachments that name any
/// file the application can read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Request {
    /// The model, by the ID its server uses.
    pub model: String,
    /// The system prompt. A field rather than a message: each API puts it where it expects it,
    /// as a system message, `instructions`, or `system`. An instruction given later in the
    /// conversation is a [`Message::system`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The conversation, in order.
    #[serde(default)]
    pub messages: Vec<Message>,
    /// Tools the model may call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    /// Whether the model may or must call a tool. The default lets it decide.
    #[serde(default, skip_serializing_if = "ToolChoice::is_auto")]
    pub tool_choice: ToolChoice,
    /// The shape of the answer. The default is text.
    #[serde(default, skip_serializing_if = "ResponseFormat::is_text")]
    pub response_format: ResponseFormat,
    /// The most tokens to generate. The Messages API needs it in every request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Sampling temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Reasoning effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Effort>,
    /// Whether to ask a Chat Completions server for token usage. Unset means the client's
    /// default, which is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
    /// Whether Chat Completions reasoning in earlier answers is sent back, under the field it
    /// arrived in. The reasoning of the Messages and Responses APIs always goes back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub send_reasoning: bool,
    /// Whether the Messages API caches the whole request, and for how long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<Cache>,
    /// Whether the Messages API caches the tools and the system prompt, and for how long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_system: Option<Cache>,
}

impl Request {
    /// Creates an empty request to `model`, by the ID its server uses. Nothing else is set: the
    /// server's defaults apply.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("qwen3-27b").user("Why do rivers meander?");
    /// assert_eq!(request.model, "qwen3-27b");
    /// ```
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
            response_format: ResponseFormat::Text,
            max_tokens: None,
            temperature: None,
            reasoning: None,
            include_usage: None,
            send_reasoning: false,
            cache: None,
            cache_system: None,
        }
    }

    /// Sets the system prompt, replacing one set before.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("m").system("Be precise.").user("Name a river.");
    /// assert_eq!(request.system.as_deref(), Some("Be precise."));
    /// ```
    pub fn system(mut self, prompt: impl Into<String>) -> Self {
        self.system = Some(prompt.into());
        self
    }

    /// Adds a user message with this text, after the messages already there.
    ///
    /// ```
    /// use svir::{Request, Role};
    ///
    /// let request = Request::new("m").user("Name a river.");
    /// assert_eq!(request.messages[0].role, Role::User);
    /// ```
    pub fn user(self, text: impl Into<String>) -> Self {
        self.message(Message::user(text))
    }

    /// Adds a message, after the ones already there: one with attachments, or one from a
    /// stored conversation.
    ///
    /// ```
    /// use svir::{Image, Message, Request};
    ///
    /// let request = Request::new("m").message(
    ///     Message::user("What is in this picture?").with(Image::path("photo.jpg")),
    /// );
    /// assert_eq!(request.messages[0].parts.len(), 2);
    /// ```
    pub fn message(mut self, message: Message) -> Self {
        self.messages.push(message);
        self
    }

    /// Adds the model's answer, with its text, tool calls, and reasoning, in the order they
    /// arrived: the next request of a conversation or of a tool loop needs it as it came. Calls
    /// the output limit cut off are left out.
    ///
    /// ```
    /// use svir::{Completion, FinishReason, Request, Role};
    ///
    /// let mut done = Completion::new(FinishReason::Stop);
    /// done.text = "The Svir.".into();
    ///
    /// let request = Request::new("m").user("Name a river.").assistant(done).user("Another?");
    /// assert_eq!(request.messages[1].role, Role::Assistant);
    /// ```
    pub fn assistant(self, done: Completion) -> Self {
        self.message(Message::from(done))
    }

    /// Adds the result of tool call `call_id`, as a tool message of its own. A failed call is
    /// added with [`ToolResult::error`] and [`message`](Self::message) or
    /// [`tool_results`](Self::tool_results).
    ///
    /// ```
    /// use svir::{Request, Role};
    ///
    /// let request = Request::new("m").tool_result("call-1", "12:00");
    /// assert_eq!(request.messages[0].role, Role::Tool);
    /// ```
    pub fn tool_result(self, call_id: impl Into<String>, content: impl Into<String>) -> Self {
        self.message(Message::tool_result(ToolResult::new(call_id, content)))
    }

    /// Adds tool results, one message each, in order: what
    /// [`Toolbox::call_all`](crate::Toolbox::call_all) returns.
    ///
    /// ```
    /// use svir::{Request, ToolResult};
    ///
    /// let request = Request::new("m").tool_results([
    ///     ToolResult::new("call-1", "12:00"),
    ///     ToolResult::error("call-2", "no such city"),
    /// ]);
    /// assert_eq!(request.messages.len(), 2);
    /// ```
    pub fn tool_results(mut self, results: impl IntoIterator<Item = ToolResult>) -> Self {
        self.messages
            .extend(results.into_iter().map(Message::tool_result));
        self
    }

    /// Adds a tool the model may call. Answering its calls is the caller's; a tool set does
    /// both, with [`tools`](Self::tools).
    ///
    /// ```
    /// use svir::{Request, Tool};
    ///
    /// let request = Request::new("m").tool(Tool::new("now", "The current time."));
    /// assert_eq!(request.tools[0].name, "now");
    /// ```
    pub fn tool(mut self, tool: Tool) -> Self {
        self.tools.push(tool);
        self
    }

    /// Adds the tools of a tool set, such as [`Tools`](crate::Tools). The request takes their
    /// descriptions; answering the model's calls stays with the tool set.
    ///
    /// ```
    /// use svir::{Request, Tool, Tools};
    ///
    /// let now = Tool::new("now", "The current time.");
    /// let tools = Tools::new().add_tool(now, |_: serde_json::Value| async { "12:00" });
    /// let request = Request::new("m").tools(&tools).user("What time is it?");
    /// assert_eq!(request.tools.len(), 1);
    /// ```
    pub fn tools(mut self, toolbox: &(impl Toolbox + ?Sized)) -> Self {
        self.tools.extend(toolbox.tools());
        self
    }

    /// Lets the model call a tool, forbids it, or requires a call, of any tool or of one by
    /// name.
    ///
    /// What cannot be met fails when the request is encoded, with
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported): a call required of a request
    /// that offers no tools, or of a tool it does not offer. A server that does not take the
    /// choice rejects the request; it is never left out, since the answer would not be what was
    /// asked for.
    ///
    /// The answer is not checked against the choice: a server may take it and not keep it, as
    /// LM Studio does with `Required`. [`Completion::calls`] says what the model called.
    ///
    /// ```
    /// use svir::{Request, Tool, ToolChoice};
    ///
    /// let request = Request::new("m")
    ///     .tool(Tool::new("now", "The current time."))
    ///     .tool_choice(ToolChoice::tool("now"))
    ///     .user("What time is it?");
    /// ```
    pub fn tool_choice(mut self, choice: ToolChoice) -> Self {
        self.tool_choice = choice;
        self
    }

    /// Asks for the answer as JSON, or as JSON that matches a [`Schema`]. Read it with
    /// [`Completion::parse`].
    ///
    /// A server that does not take the format rejects the request; it is never left out, since
    /// the answer would not be what was asked for. A model may refuse to answer in it: the
    /// finish is then [`FinishReason::Refusal`](crate::FinishReason::Refusal), and the text says
    /// why.
    ///
    /// A server may hold a reasoning model's reasoning to the format too, and send the whole
    /// answer as reasoning and no text: LM Studio does with reasoning on. Ask such a server for
    /// [`Effort::Off`] with the format.
    ///
    /// ```
    /// use svir::{Request, ResponseFormat};
    ///
    /// let request = Request::new("m")
    ///     .response_format(ResponseFormat::Json)
    ///     .user("Three rivers of Russia, as a JSON object.");
    /// ```
    pub fn response_format(mut self, format: impl Into<ResponseFormat>) -> Self {
        self.response_format = format.into();
        self
    }

    /// Sets the reasoning effort. Unset, the model's default applies; [`Effort`] says how each
    /// wire API sends it.
    ///
    /// ```
    /// use svir::{Effort, Request};
    ///
    /// let request = Request::new("m").reasoning(Effort::Low).user("Name a river.");
    /// assert_eq!(request.reasoning, Some(Effort::Low));
    /// ```
    pub fn reasoning(mut self, effort: Effort) -> Self {
        self.reasoning = Some(effort);
        self
    }

    /// Sets the most tokens to generate. Unset, the server's default applies; the Messages API
    /// has none, and a request to it without this fails with
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) before it is sent.
    ///
    /// With a context size set (`ClientBuilder::context_tokens`, or `context_tokens` on an
    /// encoder), the request and this many tokens must fit in it together.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("m").max_tokens(4096).user("Name a river.");
    /// assert_eq!(request.max_tokens, Some(4096));
    /// ```
    pub fn max_tokens(mut self, tokens: u64) -> Self {
        self.max_tokens = Some(tokens);
        self
    }

    /// Sets the sampling temperature. Unset, the server's default applies.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("m").temperature(0.2).user("Name a river.");
    /// assert_eq!(request.temperature, Some(0.2));
    /// ```
    pub fn temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    /// Asks a Chat Completions server for token usage, or not, overriding the client's default
    /// (`ClientBuilder::include_usage`). The Messages and Responses APIs report usage unasked.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("m").include_usage(false).user("Name a river.");
    /// assert_eq!(request.include_usage, Some(false));
    /// ```
    pub fn include_usage(mut self, include: bool) -> Self {
        self.include_usage = Some(include);
        self
    }

    /// Sends the Chat Completions reasoning of earlier answers back, or not (the default), under
    /// the field it arrived in: for a server that wants it to carry on a train of thought.
    /// Reasoning read out of `<think>` tags is never sent back. The reasoning of the Messages
    /// and Responses APIs always goes back to its API, whatever this says.
    ///
    /// ```
    /// use svir::Request;
    ///
    /// let request = Request::new("m").send_reasoning(true);
    /// assert!(request.send_reasoning);
    /// ```
    pub fn send_reasoning(mut self, send: bool) -> Self {
        self.send_reasoning = send;
        self
    }

    /// Asks the Messages API to cache the request up to its last block: for a conversation, whose
    /// next request begins with all of this one. Nothing is cached there unless asked; [`Cache`]
    /// says what the other APIs do.
    ///
    /// A request that ends in something new each time, such as a question about the same
    /// document, needs a mark where the part that stays ends:
    /// [`cache_system`](Self::cache_system) or [`Message::cache`].
    ///
    /// ```
    /// use svir::{Cache, Request};
    ///
    /// let request = Request::new("m").cache(Cache::Short).user("Name a river.");
    /// assert_eq!(request.cache, Some(Cache::Short));
    /// ```
    pub fn cache(mut self, cache: Cache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Asks the Messages API to cache the tools and the system prompt, which come before every
    /// message: for conversations that share them.
    ///
    /// ```
    /// use svir::{Cache, Request};
    ///
    /// let request = Request::new("m")
    ///     .system("The rules of the house: ...")
    ///     .cache_system(Cache::Long)
    ///     .user("May I bring a dog?");
    /// assert_eq!(request.cache_system, Some(Cache::Long));
    /// ```
    pub fn cache_system(mut self, cache: Cache) -> Self {
        self.cache_system = Some(cache);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FinishReason, Part, Role, ToolCall};

    #[test]
    fn a_tool_round_trip_reads_as_the_conversation() {
        let mut done = Completion::new(FinishReason::ToolCalls);
        done.calls = vec![
            ToolCall::new("call-a", "lookup", r#"{"value":1}"#),
            ToolCall::new("call-b", "lookup", r#"{"value":2}"#),
        ];

        let request = Request::new("m")
            .system("Be brief.")
            .tool(Tool::new("lookup", "Look up a value."))
            .user("Use lookup")
            .assistant(done)
            .tool_results([
                ToolResult::new("call-a", "42"),
                ToolResult::new("call-b", "43"),
            ]);

        let roles: Vec<_> = request.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::Tool, Role::Tool]);
        assert_eq!(request.messages[1].parts.len(), 2);
        assert_eq!(
            request.messages[3].parts,
            [Part::ToolResult(ToolResult::new("call-b", "43"))]
        );
        assert_eq!(request.system.as_deref(), Some("Be brief."));
    }

    #[test]
    fn nothing_is_set_until_asked() {
        let request = Request::new("m");
        assert_eq!(request.max_tokens, None);
        assert_eq!(request.temperature, None);
        assert_eq!(request.reasoning, None);
        assert_eq!(request.include_usage, None);
        assert_eq!(request.tool_choice, ToolChoice::Auto);
        assert_eq!(request.response_format, ResponseFormat::Text);
        assert!(!request.send_reasoning);
        assert_eq!(request.cache, None);
        assert_eq!(request.cache_system, None);

        let request = request
            .max_tokens(16)
            .temperature(0.5)
            .reasoning(Effort::Low)
            .include_usage(false)
            .tool_choice(ToolChoice::tool("lookup"))
            .response_format(ResponseFormat::Json)
            .send_reasoning(true);
        assert_eq!(request.max_tokens, Some(16));
        assert_eq!(request.temperature, Some(0.5));
        assert_eq!(request.reasoning, Some(Effort::Low));
        assert_eq!(request.include_usage, Some(false));
        assert_eq!(request.tool_choice, ToolChoice::Tool("lookup".into()));
        assert_eq!(request.response_format, ResponseFormat::Json);
        assert!(request.send_reasoning);
    }

    #[test]
    fn a_schema_is_a_response_format_and_strict_only_when_asked() {
        let schema = Schema::new("weather", serde_json::json!({"type": "object"}));
        assert!(!schema.strict);

        let request = Request::new("m").response_format(schema.strict(true));
        let ResponseFormat::Schema(sent) = request.response_format else {
            panic!("not a schema");
        };
        assert_eq!(sent.name, "weather");
        assert!(sent.strict);
    }

    #[cfg(feature = "schemars")]
    #[test]
    fn a_schema_of_a_type_is_named_after_it() {
        /// The weather in a city.
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Weather {
            /// The city.
            city: String,
            celsius: f64,
        }

        let schema = Schema::of::<Weather>();
        assert_eq!(schema.name, "Weather");
        assert_eq!(schema.schema["type"], "object");
        assert_eq!(schema.schema["description"], "The weather in a city.");
        assert_eq!(
            schema.schema["properties"]["city"]["description"],
            "The city."
        );
        assert_eq!(schema.schema.get("$schema"), None);
        assert_eq!(schema.schema.get("title"), None);
    }
}
