# Read-only Herdr previews on Linux

The `herdr` feature of `kaji-runtime` exposes [one screen query](../../packages/kaji-runtime/src/herdr.rs) for Herdr Core 0.1.23.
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

`herdr::preview(stream, &binding, deadline)` consumes the connection.
The absolute `std::time::Instant` deadline covers socket waits.
The query checks protocol generation 1, version, advertised methods and Core ID.
It checks the launch facts and program state before and after a zero-history screen read.
Both observations must agree. The terminal must report `keep` and `rm` as false.

A `Preview` contains `State::Live` or `State::Exited(code)` and the screen text.
A complete screen can still contain private or misleading information.
The host controls disclosure and must escape the text for its display.
The runtime excludes control characters other than tab and newline.
Neither screen content nor an exit code verifies a task.

The decoder accepts one UTF-8 JSON-RPC record per request, up to 64 KiB including LF.
Each container has at most 512 entries and nesting is limited to 16 levels.
A changed launch, interrupted program, incomplete screen, or malformed reply fails the query.
An error returns no screen. A retry needs a fresh connection and authorization.

## Verification

The [runtime tests](../../packages/kaji-runtime/tests/herdr.rs) use local socket pairs.
The [release pilot](../planning/herdr.md#read-only-release-pilot) also checked the published binary.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features herdr --test herdr
```
