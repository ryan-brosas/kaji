# Ask a model for one reviewed change

Build on Linux with `cargo build --release --locked --features author`.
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
relative path and **entire contents** of one clean tracked file. Exclude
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
preview. Keep draft and fix state private, including the original file,
reply and test logs.

If generation stopped after saving the reply, repeating the same request
can finish preparing the preview without sending it again. A child journal
with only a `preparing` step has no confirmed preview. Kaji refuses to
report success for that child. Preserve it for inspection with
`kaji fix show "$draft/fix"`. Do not delete the journal to force a retry.

A host can also [verify the generated proposal through SSH](remote.md#verify-a-model-authored-proposal-on-the-host).
