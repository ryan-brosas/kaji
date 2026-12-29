# Read-only Herdr status and previews on Linux

The `herdr` feature of `kaji-runtime` exposes [two read-only queries](../../packages/kaji-runtime/src/herdr.rs) for Herdr Core 0.1.23.
The CLI has no Core commands. Kaji neither installs Core nor starts a terminal.

## Host contract

A Core connection has [account-level privileges](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/docs/security.md).
The host authenticates the local endpoint, checks the session and workspace lease, and authorizes the viewer for this program.
The host gives Kaji a fresh, exclusive `UnixStream` in plain mode.
The host keeps the socket away from viewers and untrusted processes.

`herdr::Binding` contains facts the host saved at launch.

| Field | Value |
| --- | --- |
| `core_id` | Expected Core ID, 1 to 256 bytes |
| `address` | Local terminal address such as `t7`. Names and machine paths are invalid. |
| `created_ms` | Positive creation time in milliseconds from the launch reply |
| `launch` | Expected value of the host's `kaji_launch` label, 1 to 256 bytes. A label alone cannot establish identity. |

## Result and limits

Both queries consume the connection, including on failure.
The absolute `std::time::Instant` deadline covers socket waits.
Each query checks protocol generation 1, version, advertised methods, Core ID
and the launch facts. The terminal must report `keep` and `rm` as false.

Use `herdr::status(stream, &binding, deadline)` to check the program without
requesting its screen. It returns one observation of `State::Live` or
`State::Exited(code)`. A [Core crash](../planning/herdr.md#local-reconnect-pilot)
can leave a running program with an incomplete screen. Clear the old preview
and request status over a fresh authorized connection. A missing observation
leaves the outcome unknown. Reconcile the original launch before any retry.

Use `herdr::preview(stream, &binding, deadline)` to read a zero-history screen.
It checks the launch facts and program state before and after the read.
Both observations must agree.

A `Preview` contains `State::Live` or `State::Exited(code)` and the screen text.
A complete screen can still contain private or misleading information.
The host controls disclosure and must escape the text for its display.
The runtime excludes control characters other than tab and newline.
Neither screen content nor an exit code verifies a task.

The decoder accepts one UTF-8 JSON-RPC record per request, up to 64 KiB including LF.
Each container has at most 512 entries and nesting is limited to 16 levels.
A changed launch, interrupted program or malformed reply fails either query.
Only `preview` reads the screen. An incomplete screen fails that query
without returning any text. A retry needs a fresh connection and authorization.

## Verification

The [runtime tests](../../packages/kaji-runtime/tests/herdr.rs) use local socket pairs.
The [release pilot](../planning/herdr.md#read-only-release-pilot) also checked the published binary.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features herdr --test herdr
```
