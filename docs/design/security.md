# Security

svir holds the application's credentials, and treats the server's responses and the model's
output as untrusted input. These are the guarantees it makes; how to report a breach of one is
in [SECURITY.md](../../SECURITY.md).

- Credentials are configured by the caller (`api_key`, `api_key_env`, `api_key_file`), held as a
  `Secret`, and sent only as a sensitive `Authorization` header. They never appear in `Debug`,
  `Display`, errors, or events. svir never reads environment variables or `.env` files
  implicitly (D17).
- A header the caller adds may be a credential too, so its value is withheld the same way and
  sent as a sensitive header. The headers svir writes itself cannot be set or replaced (D38).
- Errors carry no request URL and no header, and the server's own message stays out of their
  `Debug` and `Display`, the text it closes an HTTP/2 connection with included. In the message of
  an error response, which `Error::server_message` returns for a UI to show, the API key and the
  values of the caller's headers are withheld where the server repeats them whole (D19).
- Plain HTTP to a non-loopback host is refused unless the caller opts in, and redirects are not
  followed (P4).
- A response cannot make svir use memory or time without bound: bytes, events, tool calls, and
  parts have limits in both modes, a model listing has limits of its own, and the idle timeout is
  on by default (D32, P8, P23, P24).
- A request body never disagrees with the length it declared: an attachment that changed fails
  the body (P13). Only a regular file is read.
- Tool descriptions and tool arguments are data from the model. svir executes nothing on its own:
  a `Toolbox` runs only handlers the caller registered, `Tools` hands a handler only arguments
  that deserialize into its type, and a tool call is executable only once the answer is complete,
  by every word the server says about it (D5, D47).

## Messages from elsewhere

The serde form of `Message` and `Request` is for what the application stores itself (D22). svir
cannot tell who wrote a message, so in JSON from anyone else:

- an attachment can name any file the process can read, and its content goes to the model. A client
  built with `attachment_paths(false)` refuses every path (D73);
- a message can have any role, `system` included, which the model takes as the application's word
  (D72).

An application that takes messages from its users builds them from the text and the bytes it
received, or checks the role and the parts first.
