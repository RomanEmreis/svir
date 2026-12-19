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
  `Debug` and `Display` (D19).
- Plain HTTP to a non-loopback host is refused unless the caller opts in, and redirects are not
  followed (P4).
- A response cannot make svir use memory or time without bound: bytes, events, and tool calls
  have limits in both modes, and the idle timeout is on by default (D32, P8).
- A request body never disagrees with the length it declared: an attachment that changed fails
  the body (P13).
- Tool descriptions and tool arguments are data from the model. svir executes nothing on its own:
  a `Toolbox` runs only handlers the caller registered, `Tools` hands a handler only arguments
  that deserialize into its type, and a tool call is executable only once the answer is complete
  (D5, D47).
