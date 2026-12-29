# Kaji

Kaji aims to combine [Pi](https://pi.dev)'s interactive coding agent with [Fabric](https://github.com/fabric-runtime/pi-fabric)'s multi-agent coordination in Rust.

The default CLI replays a read-only program offline. The opt-in `inspect`
candidate adds repository questions, source citations, and resumable sessions
on Linux x86-64. The scripted profile works on the bundled fixture.
In the [live Zro evaluation](docs/planning/PROGRESS.md#model-authored-zro-evaluation),
DeepSeek wrote Rust programs to investigate a repository and review a tested
patch. See the [Fabric comparison](docs/planning/fabric-compatibility.md)
for current limits. Default enablement remains pending operator review.

## Choose a build

Use the default build for replay. On Linux, select optional features with `forge build --features`.
Run `kaji --help` to see the commands in your build.

| Feature | Workflows |
| --- | --- |
| `profiles` | [Compare MCP settings](docs/releases/profiles.md), [stage isolated projects](docs/releases/profiles.md#stage-an-isolated-project), and [select skills by digest](docs/releases/skills.md) on Linux |
| `inspect` | [Ask a question](docs/releases/inspect.md), [run a saved program](docs/releases/program.md), [review with a named program or skill](docs/releases/review.md), [publish programs and prompts](docs/releases/mcp.md), [call a registered MCP tool](docs/releases/import.md) |
| `daemon` | [Keep one scripted session running](docs/releases/daemon.md) on a private Linux socket. Includes `inspect`. |
| `hub` | [Watch one session in a browser](docs/releases/hub.md) behind an authenticated HTTPS gateway. Includes `inspect`. |
| `terminal` | [Open a read-only Inspector panel](docs/releases/inspect.md#inspect-repeated-events-in-the-terminal) on a saved delivery list. Includes `inspect`. |
| `inspect,fix` | [Read a peer's assignments and inbox over local MCP](docs/releases/mcp.md#observe-one-team-peer) or [authorize one board message](docs/releases/mcp.md#authorize-one-local-message) |
| `inspect,author` | [Investigate, edit, test and delegate review in one resumable task](docs/releases/work.md) |
| `author` | [Ask a model for a reviewed edit](docs/releases/author.md) with a separate disclosure approval |
| `fix` | [Review and compare patches](docs/releases/fix.md), [coordinate a team](docs/releases/team.md), [collect a detached test job](docs/releases/job.md), [inspect a tested patch with Fovea or Contour](docs/releases/adapters.md) |
| `remote` | [Request a review over SSH](docs/releases/remote.md) or run local programs and reviewers without a model provider |
| `remote,fix` | [Verify an approved job](docs/releases/remote.md#verify-a-prepared-fix-on-an-existing-host) and [coordinate authenticated peers](docs/releases/team.md#connect-independent-peers-over-ssh) over SSH |

Rust hosts can enable independent features of `kaji-runtime`.
`codex` [tracks one app-server turn](docs/releases/codex.md) and checks its status after reconnect.
On Linux, two more features work with local processes.
`pi` tracks [one Pi RPC prompt](docs/releases/pi.md) through acknowledgment and settlement.
`herdr` reads [one screen from a local Core session](docs/releases/herdr.md).

See [delivery progress](docs/planning/PROGRESS.md) for current limits and the
[planning index](docs/planning/README.md) for design proposals.

## Run locally

Use [Prism Forge](https://github.com/0xtlt/forge) v0.2.4 with Rust 1.101.0.
On Linux x86-64 with glibc, install rustup, a C toolchain, curl and tar.
From the checkout, run the [installer](tools/setup-forge.sh) once. It checks
the release archive, CLI and compiler plugin against pinned SHA-256 values.

```sh
tools/setup-forge.sh
export PATH="$HOME/.forge/bin:$PATH"
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge run --locked -- --help
forge run --locked -- --version
forge run --locked -- run examples/members.json Cargo.toml
```

Keep the exports in your shell for later builds. To isolate Forge from
another installation, set `FORGE_HOME` before setup and put
`$FORGE_HOME/bin` first on your PATH. Use the matching [upstream release](https://github.com/0xtlt/forge/releases/tag/v0.2.4)
on other supported hosts. Kaji's release checks target Linux x86-64.
Forge uses Cargo to resolve the workspace and lockfile. The [build guide](docs/planning/verification.md#prism-forge)
explains how to check the compiler and local cache.

The example finds lines containing `members =` and takes the first match.
It prints `members = ["apps/cli", "packages/kaji-runtime"]`. To count matches instead, replace
the second step in the example with `{"op":"count"}`.

## Try the inspection candidate

Follow [Install and try Kaji inspect](docs/releases/inspect.md) for a private
fixture, the supported questions, and recovery commands. Use
`--profile scripted` for offline runs. The default grants are `src/main.rs` and
`tests/cli.rs` under the current directory. Use repeated `--file RELATIVE`
arguments to replace them. Keep session data outside the
checkout. Press Ctrl-C to request a stop, then use `session show` to check
the result before `resume`.

The paid `zro` profile selects DeepSeek V4.1 Flash 1214 on Zro. The
`deepseek` profile connects to DeepSeek directly. Both can disclose the
question and source excerpts. Zro can also receive a partial Rust outline.
Each needs its own approved host profile
and key. Read the [provider limits](docs/releases/inspect.md#live-provider-boundary)
before use. Keep the matching inspector for existing sessions when
switching back to replay.

## Review a patch

Build with `--features fix` on Linux to [preview a patch](docs/releases/fix.md)
in an independent checkout. Approve a test command, compare its baseline
and candidate reports, then discard the work or export the accepted patch.
The original checkout stays untouched.

To [start with a model proposal](docs/releases/author.md), enable `author`.
Review exactly what will be sent before generating the edit. A recorded
reply exercises the workflow offline. The test command and final acceptance
require their own decisions. For a team, the lead can also
[require a second reviewer](docs/releases/team.md#require-independent-review)
before dependent work starts.

The [lease controller](docs/releases/leases.md) is a Rust API for hosts
that already have a provider adapter. It tracks uncertain launches,
worker claims, exported artifacts, deletion and final invoices.

## How replay works

- [The CLI](apps/cli/src/main.rs) builds `kaji`. The host selects the program and input files.
  Both must be UTF-8. The CLI limits the program to 64 KiB.
- **kaji_runtime::agent** owns the conversation. Implement `Provider::next` to request
  a program or finish with an answer. Each provider call costs one turn.
  Errors end the run. The replay provider takes two turns.
- **kaji_runtime::fabric** executes 1–32 steps on up to 1 MiB of supplied text.
  Each program starts with the original input. Only its final result (up to
  8 KiB) enters history alongside the call. A program has no filesystem,
  network or shell operations.

Steps operate on lines in order. `contains` matches a case-sensitive literal
`text`, `take` keeps the first N `lines`, and `count` replaces the current
lines with one decimal number. An empty selection counts as zero.

## Development

The [Cargo workspace](Cargo.toml) builds the CLI by default. Both Rust
packages use the root lockfile. The CLI embeds the Hub assets at build
time when you enable `hub`.

| Where to work | What lives there |
| --- | --- |
| [apps/cli](apps/cli) | Command parsing, terminal output, the [local daemon](apps/cli/src/inspect/daemon.rs), the Hub host and [CLI tests](apps/cli/tests) |
| [apps/hub](apps/hub) | Browser timeline and Inspector panel. Rebuild the CLI after editing these files |
| [packages/kaji-runtime](packages/kaji-runtime) | Embeddable Rust library, session journal, providers, guest programs, and team coordination |
| [tests/fixtures](tests/fixtures) | Shared inputs for the runtime, CLI, and recorded evaluations |
| [examples](examples) | Programs and skills you can run with Kaji |
| [docs/releases](docs/releases) | Operator guides for available features |
| [docs/planning](docs/planning) | Roadmap, release evidence, and [independent experiments](docs/planning/examples) |

Use the [Rust module map](docs/planning/rust-architecture.md#source-layout)
to trace a change from a CLI command to its runtime owner and tests.

Run the core checks from the repository root. The combined test needs
[Linux sandbox support](docs/releases/fix.md#scope-and-recovery) and an init
or subreaper that collects [detached workers](docs/releases/job.md).
[CI](.github/workflows/ci.yml) also checks each profile in isolation, runs
offline evaluations and checks the release binary sizes.

```sh
forge fmt --all --check
forge clippy --workspace --all-targets --all-features --locked -- -D warnings
forge test --workspace --locked --no-llvm-fallback
KAJI_REQUIRE_SANDBOX=1 forge test --workspace --locked --all-features --no-llvm-fallback
```
