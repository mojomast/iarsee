# Optional Studio model providers

The desktop host can offer an explicitly requested suggestion for an existing
editable Studio draft. The adapter returns an inert `iarsee_studio::Project`
for comparison. It cannot install an app, run generated code, approve claims,
write a file, grant permissions or change the active editor.

## Desktop workflow

1. Open App Studio and create an editable draft or explicitly remix a
   reviewed project. **Model suggestions** is available on editable drafts.
2. For remote use, first select **Provider keys** on the canvas. Review the
   complete HTTPS chat URL before saving or removing a key. The protected
   store accepts lowercase DNS names without explicit ports. A saved key
   also authenticates model discovery on that same origin under `/v1`.
   Loopback requests are anonymous.
3. Enter the server base ending in `/v1`. Review discovery or enter a model
   ID directly. Review the fixed sample test separately if needed. A server
   may charge for the test.
4. Enter an instruction and select the context to include. Check the exact
   request, including the output schema, before choosing **Send once**.
   Suggestions require streaming support. Only complete validated layouts
   reach the preview. Closing discards the review and aborts outstanding
   provider work; a confirmed vault write may still finish.
5. Compare the preview with the original draft. Iterate with another reviewed
   request or choose **Apply to local draft**. Saving, sharing and running are
   separate actions. Existing control slots and project identity are preserved.

## Compatible servers

Use a canonical base ending in `/v1`. Examples below identify endpoints;
the adapter has no default destination or automatic discovery traffic.

| Server | Example base | Primary documentation |
| --- | --- | --- |
| OpenAI or compatible HTTPS | `https://api.openai.com/v1` | [Models](https://developers.openai.com/api/reference/resources/models/methods/list/), [Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create/), [Structured Outputs](https://developers.openai.com/api/docs/guides/structured-outputs/) |
| Ollama | `http://127.0.0.1:11434/v1` | [OpenAI compatibility and supported fields](https://docs.ollama.com/openai), [Structured outputs](https://docs.ollama.com/capabilities/structured-outputs) |
| llama.cpp | `http://127.0.0.1:9931/v1` or the configured server port | [llama-server options, model list and JSON schema support](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) |
| LM Studio | `http://127.0.0.1:1234/v1` | [Models](https://lmstudio.ai/docs/developer/openai-compat/models), [Structured Output](https://lmstudio.ai/docs/developer/openai-compat/structured-output) |

All four use a common compatibility API. Check the actual listening port.
HTTP accepts only `127.0.0.1` or `[::1]` with an explicit non-default port.
Use numeric addresses instead of `localhost` to avoid name resolution.
HTTPS requires a canonical origin and uses normal TLS verification. Paths
other than `/v1` (optional trailing slash), credentials in URLs, query strings
and fragments are rejected. Redirects, proxy discovery, automatic retries
and decompression are disabled.

Loopback describes the first hop. A local server may log requests, start a
model, forward prompts or use cloud inference. Model IDs containing `cloud`
are excluded on loopback, but aliases can hide upstream routing. Verify the
server and its configuration independently before sharing any text.
Model discovery does not guarantee support for structured generation.

## Desktop integration

`app_studio::provider` uses the desktop dependencies:
`reqwest` 0.12.28 with `default-features = false` and `rustls-tls`, `tokio`
1 with the existing `full` features, `serde` with `derive`, `serde_json`,
`zeroize` and `iarsee-studio`. Bodies use manual JSON encoding and
`Response::chunk()`; no additional `json`, `blocking` or `stream` flags.

`Endpoint` is cloneable. Each fallible method returns `Result<T, &'static str>`.
Use the host's Tokio runtime for async methods:

```rust
let endpoint = provider::Endpoint::parse(base_url)?;
let destination = endpoint.as_str();
let loopback = endpoint.is_local();
// Separate explicit actions; never run this sequence automatically.
let ids: Vec<String> = endpoint.models(key).await?;
endpoint.test(model, key).await?;
let body: String = endpoint.preview(model, prompt, &draft, context)?;
let candidate: iarsee_studio::Project =
    endpoint.generate(model, prompt, &draft, context, key).await?;
```

`base_url`, `model` and `prompt` are `&str`. `key: Option<&str>` is a borrowed
bearer token from the protected host, scoped to this exact endpoint. Remote
requests require it. Anonymous loopback uses `None`. Never default to a
credential for another endpoint. Do not obtain keys from project files,
prompts, environment variables or clipboard history. There is no token cache.
The authorization header is marked sensitive and its temporary formatting
buffer is zeroized. The host owns the original secret and its lifetime.

1. **Discover** uses `GET /v1/models` and returns up to 256 unique supported
   model IDs. Treat IDs as untrusted display text. **Test** sends a fixed
   synthetic fruit poll request to the chosen model and validates its result.
   This may load a model or incur charges.
2. **Review before sending.** Show the destination, model, exact body and
   whether authorization will be sent. `preview` performs no I/O. Bind a
   one-use confirmation to the destination, credential selection, model,
   prompt, context and exact draft. Invalidate it on changes or cancellation.
3. **Generate or iterate.** `POST /v1/chat/completions` requests a single
   strict `json_schema` layout. Use the previous candidate as
   `base` to iterate, with fresh review for every request. No conversation
   history is retained. Abort the Tokio task or drop the request future to
   cancel. Dropping a `JoinHandle` alone detaches its task. Cancellation
   cannot retract data already sent or guarantee the server stops billing.
4. **Review before applying.** Discard late results after a change of draft,
   request, endpoint or overlay. Compare and preview on the original local
   draft, then use `source_edit::apply_source` with its exact original
   `source_json` only after explicit confirmation. Received projects must
   complete a separate remix first. Never resume provider output as a trusted
   snapshot. Treat suggested strings as plain text and verify rights before
   distributing any resulting project.

### Optional streaming

The original `preview` and `generate` methods still use ordinary JSON.
For server-sent events (SSE), use this pair **instead**. Switching modes
changes the reviewed request and requires fresh confirmation.

```rust
let body = endpoint.preview_stream(model, prompt, &draft, context)?;
// After confirming this exact body and destination:
let candidate = endpoint.generate_stream(
    model, prompt, &draft, context, key,
    |content_bytes, content_deltas| {
        // Publish only these cumulative counts to the current UI operation.
    },
).await?;
```

`preview_stream` returns `Result<String, &'static str>` without I/O. Its JSON
sets `stream: true`. `generate_stream` returns `Result<Project, &'static str>`
and takes a final `impl FnMut(usize, usize) + Send` callback. Each nonempty
content delta reports cumulative decoded UTF-8 bytes and the number of such
deltas. Counts can advance before a later failure. They do not indicate token
usage or successful validation. Keep the callback nonblocking, coalesce UI
updates and discard counts when the request is cancelled or superseded.

The adapter sends one POST with `Accept: text/event-stream`. It accepts
UTF-8 `data:` events separated by blank lines (LF or CRLF), including
multiline data and comments before completion. Network chunks can split
UTF-8 characters, lines and events. Limits are 256 KiB for the response
body, 64 KiB per line and joined event payload, 4096 JSON events, and
32 KiB of assembled content. The same 90-second deadline covers the entire
stream, including the terminal HTTP framing.

Each completion chunk must describe choice zero. A `stop` finish reason,
at most one optional usage-only event, `[DONE]` and clean HTTP completion
must precede Studio validation. The caller never receives partial text.
Malformed frames, incompatible delta fields, refusals, tool calls, truncation,
trailing events, timeouts and interrupted transfers yield no candidate.
Dropping the future or aborting its Tokio task discards the decoder. There
is no reconnection, automatic retry or fallback request. The ordinary
capability test checks non-streaming generation only.

### Disclosure and limits

Every generation sends the selected model, instruction, fixed schema and
current number of control slots. `provider::Context` selects additional data:

| Value | Additional outgoing fields |
| --- | --- |
| `None` (default) | No project text |
| `Appearance` | Title and accent |
| `Controls` | Ordered control kinds, labels, counter steps and poll choices |
| `All` | Both appearance and control values |

No automatic collection of project or control IDs, authors, ancestry, source
claims, room messages, votes, counters, files or account state. Text typed
into the prompt or included in selected fields is shared verbatim. Context
controls disclosure; a candidate may change any editable presentation field.
Slots keep their local IDs by position, so use Studio's layout controls to
add or remove slots before asking for a different layout.

Prompts allow 1–1024 UTF-8 bytes on one line. The request limit is 64 KiB.
The token budget is 4096 (`max_tokens` locally, `max_completion_tokens`
remotely). Discovery has a 12-second deadline; generation and test have
90 seconds. Connection timeout is 5 seconds. The HTTP body limit is 256 KiB
including chunked responses. The returned JSON text and exported Studio
project must each fit 32 KiB. Truncation, refusals, tool calls, extra layout
fields, malformed output and invalid Studio values fail closed. Errors use
fixed messages without server bodies, URLs, prompt text or credentials.
There is no fallback to free text or a different provider.

Verification uses synthetic loopback fixtures. Hosted services and real
model behavior are outside this test coverage.
