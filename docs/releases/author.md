# Ask a model for one reviewed change

Build on Linux with `forge build --no-llvm-fallback --release --locked --features author`.
This adds model proposals to the [fix workflow](fix.md). Replay remains the
default. The author profile does not enable inspect.

## Try a recorded reply

Use a private directory outside the checkout. This example assumes a clean,
committed file named `answer` containing the single line `wrong`.

```sh
parent=$(mktemp -d)
draft="$parent/draft"
kaji fix draft "$draft" answer --profile recorded "Correct the answer" -- /usr/bin/grep -qx right answer
kaji fix draft-show "$draft"
printf '%s' '{"before":"wrong","after":"right"}' > "$parent/reply.json"
kaji fix generate "$draft" DRAFT_DIGEST --reply "$parent/reply.json"
kaji fix show "$draft/fix"
```

Use the draft's `digest` for DRAFT_DIGEST. Review the entire request,
checkout, target and test command first. Only `plan.request.body` is a
provider payload. A recorded reply can come from your own offline model.
It must be a single UTF-8 JSON object, at most 16 KiB, with only the
string fields `before` and `after`. The old text must match exactly once.

## Propose a new file

Use `kaji fix draft-create` or `author::draft_create` to approve one new
text file. Choose a path at the repository root or inside an existing
committed directory. The file must be absent from HEAD, the index and
the checkout. Kaji rejects symlink parents and existing entries, even
when Git ignores them.

```sh
parent=$(mktemp -d)
draft="$parent/draft"
kaji fix draft-create "$draft" greeting.txt --profile recorded "Write hello on one line" -- /usr/bin/python3 -c 'from pathlib import Path
assert Path("greeting.txt").read_bytes() == b"hello\n"'
kaji fix draft-show "$draft"
printf '%s' '{"content":"hello\n"}' > "$parent/reply.json"
kaji fix generate "$draft" DRAFT_DIGEST --reply "$parent/reply.json"
```

Check `plan.mode` for `create` and confirm `plan.file`, the instruction
and the test before generation. The reply must contain only `content`,
a nonempty string without NUL. The 16 KiB limit covers the entire JSON
reply. Kaji preserves the text's final newline if present.

Review the proposed addition with mode `100644`. Follow the
[verification and acceptance steps](#cancel-or-verify-a-draft).
Kaji checks for collisions again before generation, during verification
and before acceptance. It cannot lock out other writers. Acceptance
authorizes patch export only. Check the destination again before applying
an exported patch. For a delegated task, use
[work plan-create](work.md#plan-one-new-file) to bind the new path before
investigation. Regression pairs and integrations retain both parents'
`required_absent` paths. A fork starts a separate operator-supplied patch.

## Review multiple edits in one file

Use `kaji fix draft-batch` with the same arguments as `draft`, or call
`author::draft_with_mode` with `EditMode::Batch`. Review the new disclosure
and use its digest for `generate`. For the example above, the reply can be

```json
{"edits":[{"before":"rong","after":"ght"},{"before":"w","after":"ri"}]}
```

Supply 1 to 16 replacements within the same 16 KiB reply limit. Each
`before` must be nonempty and unique in the original file. Adjacent ranges
are allowed. Overlaps, ambiguous matches (including `aa` in `aaa`), empty
changes and references to text introduced by another edit reject the whole
batch. Kaji applies the ranges from the end of the file, preserving untouched
bytes. Review, verify and accept the resulting patch as a unit.
For a delegated task use [work plan-batch](work.md#plan-several-edits-in-one-file).
Ordinary `fix draft` and `work plan` approvals authorize one replacement.

## Review edits to several files

Use `fix draft-files` for two to four distinct, clean, tracked text files.
The operator names every file in order before approving disclosure. With
`wrong` in `answer` and `old` in `second`, prepare a recorded example.

```sh
parent=$(mktemp -d)
draft="$parent/draft"
kaji fix draft-files "$draft" answer second --profile recorded "Correct both" -- /usr/bin/python3 -c 'from pathlib import Path
assert Path("answer").read_text().strip() == "right"
assert Path("second").read_text().strip() == "new"'
kaji fix draft-show "$draft"
```

Check `plan.file`, `plan.additional_files`, the request body and test
command before using the draft digest. Each reply group must be nonempty
and apply to the corresponding original. The model cannot supply paths.

```json
{"files":[[{"before":"wrong","after":"right"}],[{"before":"old","after":"new"}]]}
```

Save this reply outside the checkout and use the same `generate` and
verification steps as above. All files share the 16-edit, 16 KiB reply
and 256 KiB patch limits. An invalid group prevents the whole preview.
A changed target blocks generation. One verification covers both the
original failure and the combined candidate. Acceptance exports one patch.

The Rust entry point is `author::draft_files`. For delegated review,
authorize [work plan-files](work.md#plan-edits-across-several-files)
separately. Single-file approvals cannot authorize this disclosure.
Keep a current reader for drafts containing `additional_files`.

## Cancel or verify a draft

To withdraw a ready draft, use `kaji fix draft-cancel "$draft" DRAFT_DIGEST`.
Check for `cancelled` with `fix draft-show`. The decision survives restart
and blocks both paid generation and recorded replies. A reserved send may
already have reached the provider. Cancellation is refused after reservation,
including when the outcome is unknown.

Generation produces a [private proposal](fix.md#review-and-verify). The
operator selects the file and command. The model has no tools. Its reply
cannot change the grant, launch a command or approve a patch. Treat the
proposed code as untrusted, including when the approved test runs it.

```sh
kaji fix verify "$draft/fix" PROPOSAL_DIGEST
kaji fix accept "$draft/fix" TESTED_DIGEST
kaji fix patch "$draft/fix" > "$parent/change.patch"
```

Read each new digest and both test reports before the next decision. Use
`fix discard` for rejection. The original branch stays unchanged.

## Live submission

Configure the [approved provider profile](inspect.md#live-provider-boundary)
with `guest` set to false. Verify the price and account limit before sending.
Prepare a new draft with `--profile zro` or `--profile deepseek`. No key
is needed at this step. The exact request includes the instruction,
relative paths and **entire contents** of all selected existing files.
A create draft sends the instruction and the new path. Exclude
secrets. A live request is limited to 6,912 rendered bytes and 1,024 output
tokens. The host must approve the bound for this model and request format.

Only after checking the request, account binding and maximum charge, provide
the matching key through the host environment. With Zro run
`kaji fix generate "$draft" DRAFT_DIGEST --profile zro`. This authorizes
one paid attempt. Each new draft has its own reservation. Kaji has no
account-wide view of spending.

A draft expires after 15 minutes. Check `fix draft-show` after an interruption.
An unchanged `ready` draft has no recorded dispatch. An `unconfirmed` send
requires reconciliation with the provider. This includes dropped connections
and incomplete streams, even if Kaji received token counts before the stream
ended. Older drafts with the rejection code `interrupted` also appear as
`unconfirmed`. Both rejected and interrupted requests can be billable.
Recorded usage is an input/output token pair. Check the provider for charges.
Kaji will never resend an attempted draft. When the response is already
`received`, repeating generation can recover its proposal or return the
current review. A changed checkout or invalid substitution blocks a new
preview. Keep draft and fix state private, including the original files,
reply and test logs.

If generation stopped after saving the reply, repeating the same request
can finish preparing the preview without sending it again. A child journal
with only a `preparing` step has no confirmed preview. Kaji refuses to
report success for that child. Preserve it for inspection with
`kaji fix show "$draft/fix"`. Do not delete the journal to force a retry.

A host can also [verify the generated proposal through SSH](remote.md#verify-a-model-authored-proposal-on-the-host).
