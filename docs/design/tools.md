# Tools

svir has no tool macro (D18). A tool set is anything implementing `Toolbox`: it describes tools
to the model (`Request::tools(&toolbox)`) and answers one call at a time (`toolbox.call(&call)`).
Neither runs a loop: feeding the results back is the caller's code (D6).

## `Tools`

`Tools`, in svir, is a plain registry.

- `Tools::new().add(name, description, handler)` derives the schema from the type of the
  handler's arguments (feature `schemars`), with `properties` on an object root even for a type
  with no fields, which LM Studio requires (see
  [wire-protocol.md](../wire-protocol.md#24-tools)). `.add_tool(tool, handler)` takes a `Tool`
  with its own schema, or one from `Tool::of::<T>(name, description)`, derived the same way, for
  a tool that needs more said, such as `strict` (D66).
- The handler's arguments are deserialized with serde, which is the validation: arguments that do
  not fit never reach it.
- A failure becomes a tool result for the model, `ToolResult::error(..)`, flagged so that each
  wire API tells it as it can; Chat Completions sends `error: ..` (D37).
- `toolbox.call_all(&calls)` answers several calls in order, and `call.parse::<T>()` parses raw
  arguments for callers without a registry.

## MCP tools

MCP tools come through neva, which implements `Toolbox` behind its `svir` feature. A function
written once with `#[neva::tool]` can be served over MCP and handed to a model in the same
process, and the tools of a remote MCP server can be handed to a model through `neva::Client`.
The exact neva API is neva's to decide.

The pieces also compose with no bridge. An MCP tool whose handler talks to models needs only neva
and a `Client`, injected through neva's dependency injection:

```rust
#[neva::tool(descr = "Ask another model")]
async fn ask(models: Dc<Models>, model: String, prompt: String) -> Result<String, Error> {
    let answer = models.get(&model)?.complete(Request::new(model).user(prompt)).await?;
    Ok(answer.text)
}
```
