//! Tools the model may call, and the calls it makes.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// A tool the model may call: a name, what it does, and the JSON Schema of its input.
///
/// A request offers it with [`Request::tool`](crate::Request::tool); a tool set such as
/// [`Tools`](crate::Tools) describes its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Tool {
    /// The name the model calls it by.
    pub name: String,
    /// What it does, for the model to decide when to call it.
    pub description: String,
    /// JSON Schema of the arguments.
    pub input_schema: Value,
    /// Whether the server must keep the arguments of a call to the schema exactly. Off by
    /// default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict: bool,
}

impl Tool {
    /// Creates a tool that takes no arguments, an object with no properties, until
    /// [`schema`](Self::schema) says otherwise.
    ///
    /// ```
    /// use serde_json::json;
    /// use svir::Tool;
    ///
    /// let now = Tool::new("now", "The current time.");
    /// assert_eq!(now.input_schema, json!({"type": "object", "properties": {}}));
    /// ```
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema: json!({"type": "object", "properties": {}}),
            strict: false,
        }
    }

    /// Creates a tool whose arguments are a `T`, with the schema derived from it and its doc
    /// comments as descriptions (feature `schemars`). Not strict.
    ///
    /// [`Tools::add`](crate::Tools::add) derives the schema the same way. This is for a tool
    /// that needs more said, such as [`strict`](Self::strict), or that is not in a registry.
    ///
    /// ```
    /// use schemars::JsonSchema;
    /// use serde::Deserialize;
    /// use svir::{Tool, Tools};
    ///
    /// #[derive(Deserialize, JsonSchema)]
    /// #[serde(deny_unknown_fields)]
    /// struct Weather {
    ///     /// The city, in English.
    ///     city: String,
    /// }
    ///
    /// let weather = Tool::of::<Weather>("weather", "The weather in a city.").strict(true);
    /// assert_eq!(weather.input_schema["additionalProperties"], false);
    ///
    /// let tools = Tools::new().add_tool(weather, |args: Weather| async move {
    ///     format!("Sunny in {}", args.city)
    /// });
    /// # let _ = tools;
    /// ```
    #[cfg(feature = "schemars")]
    pub fn of<T: schemars::JsonSchema>(
        name: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self::new(name, description).schema(schema_of::<T>())
    }

    /// Sets the JSON Schema of the arguments. Some servers refuse an object schema without
    /// `properties`, even an empty one.
    ///
    /// ```
    /// use serde_json::json;
    /// use svir::Tool;
    ///
    /// let weather = Tool::new("weather", "The weather in a city.").schema(json!({
    ///     "type": "object",
    ///     "properties": {"city": {"type": "string"}},
    ///     "required": ["city"]
    /// }));
    /// ```
    pub fn schema(mut self, schema: Value) -> Self {
        self.input_schema = schema;
        self
    }

    /// Asks the server to keep the arguments of a call to the schema exactly, or not (the
    /// default).
    ///
    /// The schema is sent as it is, and the hosted APIs refuse one that strict mode does not
    /// take: every object sets `additionalProperties` to `false`, and OpenAI also wants all of
    /// its properties required, an optional one as a type that allows `null`.
    ///
    /// On the newest Claude models, which refuse [`ToolChoice::Required`] and
    /// [`ToolChoice::Tool`], a strict tool and a prompt that asks for the call take their place.
    /// An answer there may still end without a call that fits, as
    /// [`FinishReason::SchemaMismatch`](crate::FinishReason::SchemaMismatch).
    ///
    /// ```
    /// use serde_json::json;
    /// use svir::Tool;
    ///
    /// let weather = Tool::new("weather", "The weather in a city.")
    ///     .schema(json!({
    ///         "type": "object",
    ///         "properties": {"city": {"type": "string"}},
    ///         "required": ["city"],
    ///         "additionalProperties": false
    ///     }))
    ///     .strict(true);
    /// assert!(weather.strict);
    /// ```
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}

/// The JSON Schema of `T`, without what describes the schema itself, which is of no use to a
/// model.
///
/// An object at the root always has `properties`, empty for a type with no fields, as
/// [`Tool::new`] has: schemars writes none for an empty struct, and LM Studio refuses a tool
/// whose parameters lack them. The two forms mean the same.
#[cfg(feature = "schemars")]
pub(crate) fn schema_of<T: schemars::JsonSchema>() -> Value {
    let mut schema = schemars::schema_for!(T).to_value();
    if let Some(schema) = schema.as_object_mut() {
        schema.remove("$schema");
        schema.remove("title");

        if schema.get("type").is_some_and(|kind| kind == "object") {
            schema.entry("properties").or_insert_with(|| json!({}));
        }
    }

    schema
}

/// Whether the model may call a tool, must call one, or must call a given one, set with
/// [`Request::tool_choice`](crate::Request::tool_choice).
///
/// Each wire API maps it explicitly: Chat Completions and the Responses API send `tool_choice`
/// as `none`, `required`, or a function by name; the Messages API as `none`, `any`, or a tool by
/// name. `Auto` is every server's default and is not sent; neither is `None` in a request that
/// offers no tools, since there is nothing to forbid.
///
/// The newest Claude models refuse a required call, of any tool or of a given one, and the
/// request fails with [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported). Leave the choice
/// to the model there, make the tool [`strict`](Tool::strict), and ask for the call in the
/// prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolChoice {
    /// The model decides. The default.
    #[default]
    Auto,
    /// The model may not call a tool.
    None,
    /// The model must call at least one of the tools the request offers.
    Required,
    /// The model must call the tool of this name, which the request offers.
    Tool(String),
}

impl ToolChoice {
    /// Creates the choice that the model must call the tool named `name`, which the request
    /// offers.
    ///
    /// ```
    /// use svir::ToolChoice;
    ///
    /// assert_eq!(ToolChoice::tool("now"), ToolChoice::Tool("now".into()));
    /// ```
    pub fn tool(name: impl Into<String>) -> Self {
        Self::Tool(name.into())
    }

    pub(crate) fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// A call the model made: which tool, and the arguments exactly as the model wrote them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolCall {
    /// The server's ID for this call; the result refers to it.
    pub id: String,
    /// The tool called.
    pub name: String,
    /// The arguments as the raw string received. Parse with [`parse`](Self::parse).
    pub arguments: String,
}

impl ToolCall {
    /// Creates a call, as a server would report it: for a stored conversation replayed, or a
    /// test.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    /// Parses the arguments into `T`, for a caller that answers calls without a tool set.
    ///
    /// # Errors
    ///
    /// Fails for arguments that are not JSON `T` deserializes from: the model may write any
    /// text.
    ///
    /// ```
    /// use serde::Deserialize;
    /// use svir::ToolCall;
    ///
    /// #[derive(Deserialize)]
    /// struct Weather {
    ///     city: String,
    /// }
    ///
    /// let call = ToolCall::new("call-1", "weather", r#"{"city":"Oslo"}"#);
    /// assert_eq!(call.parse::<Weather>()?.city, "Oslo");
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    pub fn parse<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        serde_json::from_str(&self.arguments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Deserialize)]
    struct Lookup {
        value: i64,
    }

    #[test]
    fn arguments_parse_on_demand() {
        let call = ToolCall::new("call-a", "lookup", r#"{"value":1}"#);
        assert_eq!(call.parse::<Lookup>().unwrap(), Lookup { value: 1 });
        assert!(ToolCall::new("x", "lookup", "{").parse::<Lookup>().is_err());
    }

    #[test]
    fn a_new_tool_takes_no_arguments() {
        let tool = Tool::new("now", "The current time.");
        assert_eq!(
            tool.input_schema,
            json!({"type": "object", "properties": {}})
        );
    }

    #[test]
    #[cfg(feature = "schemars")]
    fn a_tool_of_a_type_has_its_schema_and_is_not_strict() {
        /// A value to look up.
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Lookup {
            value: i64,
        }

        let tool = Tool::of::<Lookup>("lookup", "Look up a value.");
        assert_eq!(tool.input_schema, schema_of::<Lookup>());
        assert_eq!(tool.input_schema["required"], json!(["value"]));
        assert!(!tool.strict);
    }

    #[test]
    #[cfg(feature = "schemars")]
    fn only_an_object_root_gets_properties() {
        assert_eq!(schema_of::<String>(), json!({"type": "string"}));
    }
}
