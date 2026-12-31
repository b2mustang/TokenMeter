# Ollama and LM Studio collection and validation

`tokenmeter-gateway` is an opt-in local gateway shared by both runtimes. A client counts only if it is pointed at the gateway. The gateway forwards each request to one approved local runtime, returns the response unchanged as it arrives, and reads token counters, durations and the model name from a copy in memory. It never stores prompt or response text. The desktop starts it only when the user turns on Ollama or LM Studio. See [Collection service and validation](SERVICE_VALIDATION.md).

## Boundary

- It listens on 127.0.0.1 only. The runtime address must also be loopback and cannot be the gateway itself. A request cannot select another destination: absolute URLs and `CONNECT` are refused, and the `Host` header is replaced.
- Every request needs a random 256-bit token. It goes in `Authorization: Bearer`, in `x-api-key`, or as the first path segment for clients that only accept a base URL, such as `http://127.0.0.1:PORT/TOKEN/v1`. The gateway removes the token before forwarding. A credential meant for the runtime still reaches the runtime.
- A token in a base URL can end up in the client's own settings or logs. Prefer a header where the client supports one.
- Request bodies over 64 MiB are refused. One message of a response is read up to 8 MiB; a longer one still reaches the client, and its usage is unknown.
- The gateway handles 64 connections at once. When one disconnects, the gateway closes its connection to the runtime.
- It removes `Accept-Encoding`, because counters cannot be read from a compressed response.

## Mapping

| Runtime endpoint | Counters | Final marker |
| --- | --- | --- |
| Ollama `/api/chat`, `/api/generate` | `prompt_eval_count`, `prompt_eval_cached_count`, `eval_count`, durations | `done: true` |
| LM Studio `/api/v1/chat` | `stats.input_tokens`, `total_output_tokens`, `reasoning_output_tokens` | `chat.end` |
| Both: `/v1/chat/completions`, `/v1/completions`; LM Studio `/api/v0` equivalents | `usage` prompt, completion and total tokens | `[DONE]` |
| Both: `/v1/responses` | `response.usage` | `response.completed`, `incomplete` or `failed` |
| Both: `/v1/messages` | `usage` from `message_delta` | `message_stop` |

A non-streamed JSON response is final as a whole. Counters seen before the final marker are discarded, because they are not known to be final. A request that ends early is stored as partial, canceled or failed with unknown counters. Ollama requests that only load or unload a model are not recorded. A client error (4xx) from the runtime is counted in the gateway status and not recorded as a request.

Neither runtime documents a request ID that is unique across its endpoints. The gateway assigns a random one, so repeating a storage batch adds nothing and a client's retry counts as a new request.

The field meanings come from the runtimes' documentation, read on 2026-12-30: [Ollama usage](https://docs.ollama.com/api/usage), [errors](https://docs.ollama.com/api/errors), [OpenAI](https://docs.ollama.com/api/openai-compatibility) and [Anthropic](https://docs.ollama.com/api/anthropic-compatibility) compatibility, and LM Studio [chat](https://lmstudio.ai/docs/developer/rest/chat), [streaming events](https://lmstudio.ai/docs/developer/rest/streaming-events) and [v0 endpoints](https://lmstudio.ai/docs/developer/rest/endpoints).

## Undocumented points

These follow the published OpenAI or Anthropic shape, or the field's name. A live runtime has not confirmed them.

- Whether Ollama's `prompt_eval_count` includes the cached count. It is treated as inclusive. A cached count larger than the input makes the counters unknown. The real Ollama reported the cached count as zero in the one request checked, so this is still open.
- Whether LM Studio's `total_output_tokens` includes reasoning. It is treated as inclusive, with the same check.
- The `usage` objects of the compatible endpoints. LM Studio's pages do not show them, and Ollama's list only the Anthropic input and output fields.
- Cached input on `/v1/messages`. A nonzero cache count leaves the input unknown.

## Coverage and gaps

- Requests sent straight to the runtime, including those from the runtime's own app or command line, are not counted.
- Streamed `/v1/chat/completions` and `/v1/completions` responses usually carry usage only if the client asks for it with `stream_options.include_usage`. The gateway does not change the request, so without that option usage is unknown.
- Embedding, audio and other endpoints are forwarded and counted as `unread`. Their usage is not recorded.
- Ollama can run cloud models through the local server. Those requests are recorded like local ones and must not be used for local energy estimates.
- Browser pages cannot use the gateway directly, because a CORS preflight carries no token.
- If the receiver falls behind, observations are dropped and counted as `lost`. Responses are never delayed.

## Evidence

Tests use synthetic responses in the documented shapes over real loopback sockets. They cover split chunks at every byte boundary, missing and zero counters, cancellation before and during a response, runtime failures, token handling, destination control, size limits, and database files searched for prompt, response and token text.

The dependencies `hyper` 1.13.0, `hyper-util` 0.1.21, `http-body-util` 0.1.5, `httparse` 1.10.1, `httpdate` 1.0.4, `mio` 1.2.5, `socket2` 0.6.5, `want` 0.3.2, `try-lock` 0.2.5 and `atomic-waker` 1.1.2 are licensed under MIT, or under a choice of MIT or Apache-2.0. The GitHub Advisory Database listed no advisory for these versions on 2026-12-30. Their notices must be added to `THIRD-PARTY-NOTICES.txt` when the packaged desktop links this crate.

On 2026-12-31, with the owner's consent, one made-up prompt went through the gateway to a real Ollama 0.40.25 on Windows x64 with `gpt-oss:20b`, streamed from `/api/chat`. The input, cached and output counts that TokenMeter stored equaled those in the response. The response arrived in parts as the model wrote it. The stored files held no text of the prompt or the reply, and no token.

The same check showed that the window and the exports left out the tag of an Ollama model, so variants such as `8b` and `32b` shared one row. The database had kept them apart, so the correction also applies to earlier records.

Issues #8 and #9 stay open. They need a comparison against a real LM Studio, the other endpoints of Ollama, and Linux x64 and macOS arm64.
