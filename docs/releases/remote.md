# Run prearranged work on an existing SSH host

The opt-in Linux build (`forge build --no-llvm-fallback --release --locked --features remote`)
can request one prearranged [named review](review.md). Both ends need a
compatible build. This feature includes local program and review commands
without the inspect provider stack. The client uses `/usr/bin/ssh`. Kaji never provisions a
host, installs software or starts a service. For detached verification,
see [remote jobs](#verify-a-prepared-fix-on-an-existing-host).

## Prepare the host

The host operator assigns a dedicated unprivileged account. Restrict the
credential to the forced command `/usr/local/bin/kaji remote helper`,
disable forwarding, PTYs and user startup hooks, and ensure the command
starts in the account's protected login directory with clean standard
streams. Keep the binary and catalog under operator control. Give the
account read access to the approved checkout and write access to its
private review state. Use an immutable checkout for snapshot isolation.

As the host operator, prepare one assignment before accepting requests.
For example, with `coverage.kaji` in the trusted external catalog, run

```sh
cd /srv/project
/usr/local/bin/kaji review start "$HOME/.kaji-remote-review" "$HOME/catalog" coverage --file lib.rs
```

Check the assignment and send its original `digest` to the client operator
through a trusted channel. It binds the session, project identity, program
fingerprint and file revisions. The remote helper accepts no paths, grants,
programs or commands. It checks the protocol, runtime version, Linux CPU
architecture, reviewer and digest before dispatch. Fresh reads use the
local reviewer's revision checks and budgets. Only the review journal changes.

## Request and recover a report

Use an absolute profile path in a trusted private directory (mode 0700)
outside the project. Review, job and team commands reject profiles inside
the active Git checkout, including a linked worktree. Both the supplied
directory and its resolved location must be external. The JSON file must
belong to the directory owner and must not be writable by group or others.
Outside a Git checkout, verify the project boundary yourself. Keep directory
names to ASCII letters, digits, dots, underscores and hyphens. In that directory supply a `known_hosts` file
with an independently verified host key and a dedicated noninteractive
SSH identity named `identity`. Both files must be regular, private (mode 0600),
owned by the directory owner and free of symlinks and hard links. SSH configuration, agent use, forwarding
and prompts are disabled. Keep these files on the client.

In `PROFILE.json`, replace the example values with the approved endpoint,
account, remote Rust architecture, reviewer and original 64-digit lowercase
hex digest. Both reviewer and job profiles may also supply an integer
`port` from 1 to 65535. It defaults to 22. Pin a nonstandard endpoint
as `[host]:port` in `known_hosts`.

```json
{
  "host": "review.example.invalid",
  "account": "reader",
  "arch": "x86_64",
  "reviewer": "coverage",
  "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
}
```

```sh
kaji remote review /trusted/reader/PROFILE.json
kaji remote show /trusted/reader/PROFILE.json
```

Each invocation sends one request (512 bytes maximum) over a new SSH
connection with a 30-second exchange deadline and 512 KiB reply limit.
The JSON result attributes the session, request, receipt and outcome to the
host and account. Check `outcome.result` for guest errors. Treat report
content as untrusted and protect it like the source.

A connection or identity failure leaves the result unconfirmed. Kaji never
retries or runs the program locally. After a lost reply, use `remote show`
with the original profile. It retrieves status without executing the program.
A ready assignment may still be running. An explicit repeat of `review`
returns the same committed report, or can repeat reads if no report committed.
A changed assignment requires a new operator-approved digest. The protocol
and recovery tests run offline. Qualify the account restrictions, key pin
and host behavior separately before deployment.

## Verify a prepared fix on an existing host

Build both ends with `forge build --no-llvm-fallback --release --locked --features remote,fix`.
Use a separate unprivileged SSH account restricted to the forced command
`/usr/local/bin/kaji remote job-helper`. Apply the same login directory,
forwarding and key restrictions as above. The host must support the
[fix sandbox](fix.md#scope-and-recovery) and [detached workers](job.md),
including process reaping and a logout policy that leaves the worker alive.

The host operator creates one proposal from the trusted repository.
The state directory must be new, on private local storage outside the checkout.

```sh
cd /srv/project
state="$HOME/.kaji-remote-job"
kaji fix propose "$state" /trusted/change.patch -- /usr/bin/python3 -B tests/check.py
kaji fix show "$state"
```

Review the full patch, command, source, exclusions and 15-minute approval
window. Share the approved proposal details with the client operator through
a trusted channel. Pin the original `session` as `id` and the proposal
`digest` in a private client profile alongside `known_hosts` and `identity`.
For example, replace these sample values in `JOB.json`.

```json
{
  "host": "worker.example.invalid",
  "account": "verifier",
  "arch": "x86_64",
  "id": "37",
  "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
}
```

```sh
kaji remote job start /trusted/verifier/JOB.json
kaji remote job show /trusted/verifier/JOB.json
```

`start` authorizes the exact verification on that host. The client sends
no test arguments, patch, source or path. Each exchange has a 30-second
deadline, a 512-byte request cap and a 2 MiB response cap including JSON
escaping. The worker runs independently under the local test limits.

If a reply is lost, use `show` with the unchanged profile. It makes no
submission. `not_submitted` means no launch receipt was visible at that
instant. Otherwise, check the [job status](job.md#reattach-and-review),
cleanup flag, current digest, revision and available baseline and candidate
reports. Treat test output as private, untrusted source data. The original
receipt prevents another launch, including when the result is uncertain.
No connection failure triggers a retry or local execution.

Only the host operator can accept, discard or recover the proposal.
Inspect `kaji job show "$state" ID` on the host, including both reports
and the full patch. After reaching `awaiting_acceptance`, authorize export
on the host with `kaji fix accept "$state" CURRENT_DIGEST`. The client can
then retrieve the patch with its original profile.

```sh
kaji remote job collect /trusted/verifier/JOB.json > accepted.patch
```

Check the exit status before using the file. A repeat collection reads
the accepted patch again. Retain the journal and receipt together.
Inspect any unconfirmed state or cleanup on the host. Qualify host policy,
sandbox support and disconnect behavior before deployment.

### Verify a model-authored proposal on the host

With the `author,remote` build, the operator can prepare a
[model draft](author.md) at `$HOME/.kaji-remote-job` on the verification
host. Complete generation there. Review the resulting
`$HOME/.kaji-remote-job/fix` proposal and the exact command before allowing
the client to start it.

Set the dedicated credential's forced command to
`/usr/local/bin/kaji remote job-helper --draft`. This selects the child
journal and checks that it belongs to the parent draft. Use the child's
`session` and proposal `digest` as the job profile's `id` and `digest`.
Use the same remote start, show and collect commands as above. The host
accepts with `kaji fix accept "$HOME/.kaji-remote-job/fix" TESTED_DIGEST`.

The client cannot choose between assignments, supply a reply, generate a
proposal or approve a test by presenting the disclosure digest. Keep
provider credentials out of the SSH environment. The worker only needs
the prepared job, source and approved test tools.
