# Select local skills by digest

Use the Linux `profiles` build to inspect a directory of skills. Each
immediate subdirectory contains one `SKILL.md` and optional text files.
Kaji reads only the roots you enable. It never runs a script, expands a
Markdown link, or sends instructions to a provider.

## Review a skill

Run these commands from the Kaji checkout.

```sh
cargo build --locked --features profiles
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

Build with `cargo build --locked --features profiles,inspect`. Choose a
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

## Supported files

```text
---
name: check
description: Review the assigned evidence.
disable-model-invocation: true
kernel: kaji-rust/1
---
Read the supplied evidence before answering.
```

- Match `name` to the directory. Labels, names, and header keys allow up
  to 64 lowercase ASCII letters or digits with single internal hyphens.
- Use a literal `---` line on each side of up to 16 unique `key: value`
  fields. Supply `name`, `description`, and a nonblank body. Values have
  at most 256 bytes, start with a letter or digit, and have no trailing
  whitespace, controls, colons, or hash signs. Use plain single-line
  values. Quoted scalars and nested YAML are unsupported.
- **Omitting `disable-model-invocation` makes the skill eligible for
  discovery by other actors.** Use `true` to restrict selection to the
  operator. The only other accepted value is `false`.
- Omit `kernel` for general instructions or set it to `kaji-rust/1`.
  Other kernels and unfamiliar fields remain visible in the inventory
  with `supported` set to false. Kaji refuses to expand them.
- Enable up to eight canonical absolute roots and 128 skills in total.
  Each skill allows 32 entries including directories, four nested directory
  levels, and 64 KiB of UTF-8 text without NUL bytes. The 8 KiB limit on
  `SKILL.md` includes the header. Each path component inside a skill allows
  up to 128 ASCII letters, digits, dots, underscores, or hyphens. Hidden
  entries, links, and special files invalidate the entire scan.
- Use the [Linux filesystems supported by scan](profiles.md#scan-staged-files).
  Keep roots stable during discovery. Kaji rechecks file and directory
  identities before returning the catalog. These checks cannot provide an
  atomic snapshot across roots.
