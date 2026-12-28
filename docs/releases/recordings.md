# Replay recorded provider streams

The Rust `local` feature includes `kaji_runtime::session::ResponsesStream`
for an offline subset of OpenAI Responses. Use reviewed, sanitized SSE
bodies. The decoder accepts bytes from the caller and connects to no
endpoint. Keep prompts and credentials out of fixtures. A recording can
ask the session to read granted files, so review its calls and replay only
against an approved fixture.

## Decode one response

Pass only the body for one successful HTTP exchange. The decoder accepts
arbitrary chunks, including single bytes within a UTF-8 character. On
transport failure or cancellation call `cancel` and discard the stream.
Call `finish` only at clean EOF.

```rust
use kaji_runtime::session::{Response, ResponsesStream};

fn decode(body: &[u8]) -> Result<Response, &'static str> {
    let mut stream = ResponsesStream::new();
    for chunk in body.chunks(1024) {
        stream.push(chunk)?;
    }
    stream.finish()
}
```

Decode each response separately. Pass the ordered vector to
`ModelProfile::Recorded` or use `ModelProfile::Fixture` to require exact
excerpts before the answer. The [downstream tests](../../crates/kaji-runtime/tests/responses.rs)
show both direct and guest turns. Keep direct and guest calls in separate
recordings. Guest programs require the `guest` feature.

Use recorded handle syntax only for intentional fixture substitutions.
A direct read of `$last` uses the first hit of the last projected tool
result. A provider's original opaque handles cannot authorize reads in a
new workspace.

## Accepted stream

- Begin with `response.created` and consecutive sequence numbers from
  zero. A single `response.in_progress` can precede the output. An SSE
  event name, if supplied, must match the JSON type. A supplied model
  name must remain consistent throughout that recording.
- Supply one assistant message with one plain text part, or one to four
  function calls. Calls start in output order. Their deltas can interleave.
  Each item has its own ID. Its call ID is used for replay.
- Close each argument or text stream, text part and item. The final
  `response.completed` snapshot must agree with accumulated content,
  identities, status and ordering. End the body after its blank separator.
- The body limit is 1 MiB and each SSE record is limited to 64 KiB.
  The existing assembler checks text, argument sizes and tool schemas.
  A failed or partial response cannot return a batch. Reported input and
  output token counts are available through `usage()` before consuming the
  decoder, including after a failure that carried valid usage.

Reasoning items, annotations, images, built-in tools and mixed text and
call outputs are outside this profile. The fixture checks token totals.
It cannot confirm charges, live compatibility or automatic switching.
