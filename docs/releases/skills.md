# Select local skills by digest

Use the Linux `profiles` build to inspect a directory of skills. Each
immediate subdirectory contains one `SKILL.md` and optional text files.
Check the [file format and limits](skill-format.md) before enabling a root.
Kaji reads only the roots you enable. It never runs a script, expands a
Markdown link, or sends instructions to a provider.

## Review a skill

Run these commands from the Kaji checkout.

```sh
forge build --no-llvm-fallback --locked --features profiles
root="$PWD/examples/skills"
target/debug/kaji skills list --root samples "$root"
target/debug/kaji skills prompt --root samples "$root"
```

The private inventory includes the absolute directory, qualified ID,
description, digest, and resource names. Keep it with the operator. The
example marks `samples/inspect-unwrap` as user-only, so `prompt` writes
zero bytes. With eligible skills, `prompt` prints a JSON array of IDs,
descriptions, and digests. It previews the metadata a host could add to
a request. The `ask` command does not add skills automatically.

Repeat `--root LABEL ABS_DIR` for each trusted root. Use the full ID
even when names are unique. For example, `samples/check` and `team/check`
are separate choices. Kaji rejects a repeated label or physical root.

After reviewing the source, copy its digest from the inventory.

```sh
target/debug/kaji skills expand samples/inspect-unwrap DIGEST --argument lib.rs --budget 4096 --root samples "$root"
target/debug/kaji skills resource samples/inspect-unwrap DIGEST review.kaji --root samples "$root"
```

Replace `DIGEST` with the 64 lowercase hexadecimal digits. Each command
rescans the roots. The BLAKE3 digest covers the qualified ID, absolute
directory, and all file names and bytes. If the digest changes, inspect
the new files before selecting them. A digest does not authenticate a publisher.

Expansion returns one JSON object. The original instructions and optional
argument stay in separate fields. The argument accepts up to 1,024 UTF-8
bytes. Supply an exact resource name from the inventory to read one
bundled text file. To run the checked review program separately, follow
the [review skill guide](review.md#select-a-review-skill). That command
uses its own approval digest and explicit file grants.

For `prompt`, `expand`, and `resource`, put `--budget BYTES` just before
the roots to limit the complete serialized output. Use decimal bytes.
If the output exceeds the budget, Kaji reports the required size on
stderr and writes nothing to stdout.

## Share eligible prompts over MCP

Build with `forge build --no-llvm-fallback --locked --features profiles,inspect`. Choose a
root whose public instructions you have reviewed. Start one process per client.

```sh
target/debug/kaji mcp skills --root samples "$root"
```

After [initialization](mcp.md#protocol-and-limits), use `prompts/list`.
This example returns an empty list because the sample is user-only.
For an eligible skill, pass the listed `LABEL/NAME@DIGEST` to `prompts/get`
with no arguments. The result is a user message containing the instructions.
The server offers no tools or resource reads. It rejects a listing above
63 KiB before accepting requests.

The process pins the original bytes. Stop the process to revoke access or
load a new version. A client can keep anything it already received.
Client identity claims never grant operator rights. Keep private skills
outside workspaces readable by other actors. Anyone who can run the
operator CLI with your file access can read them.
