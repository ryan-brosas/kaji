# Review on an existing SSH host

The opt-in Linux build (`cargo build --release --locked --features remote`)
can request one prearranged [named review](review.md). Both ends need a
compatible build. This feature includes local program and review commands
without the inspect provider stack. The client uses `/usr/bin/ssh`. Kaji never provisions a
host, installs software or starts a service.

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
outside the project. Keep directory names to ASCII letters, digits, dots,
underscores and hyphens. In that directory supply a `known_hosts` file
with an independently verified host key and a dedicated noninteractive
SSH identity named `identity`. Both files must be regular, private (mode 0600),
owned by the directory owner and free of symlinks and hard links. SSH configuration, agent use, forwarding
and prompts are disabled. Keep these files on the client.

In `PROFILE.json`, replace the example values with the approved endpoint,
account, remote Rust architecture, reviewer and original 64-digit lowercase
hex digest.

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
