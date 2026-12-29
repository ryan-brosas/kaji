# Run one local scripted session after the client exits

Use this Linux x86-64 trial to check admission, reconnect and recovery with
the bundled fixture. The optional `daemon` feature includes `inspect`.
Replay remains the default. The daemon opens a Unix socket and takes the
same writer lock as the foreground CLI. It starts no network listener.

**Use only the fixture question below.** Every ask or follow-up plays
the same recording against `src/main.rs` and `tests/cli.rs`. A different
question changes the saved input and its retry identity. It does not
select a different answer. No provider or key is needed.

## Start a session

Follow the [inspect prerequisites](inspect.md#install-a-private-copy).
Start at the Kaji source root in Bash. Use a short, private local path
outside the checkout. Keep the socket and state directories separate.
The full socket path must fit in 107 bytes.

```bash
forge build --no-llvm-fallback --locked --offline --release -p kaji --features daemon
bin="$PWD/target/release/kaji"
trial=$(mktemp -d "$HOME/kaji-owner.XXXXXXXX")
cp -R tests/fixtures/inspect/repo "$trial/repo"
cd "$trial/repo"
git init -q
git add .
mode=direct
state="$trial/state"
run="$trial/run"
args=(--profile scripted --mode "$mode" --state-dir "$state" --socket-dir "$run")
"$bin" daemon start --new "${args[@]}" > "$trial/ready.json"
cat "$trial/ready.json"
id=$(python3 -c 'import json; print(json.loads(input())["session"])' < "$trial/ready.json")
```

For guest execution, repeat the trial with a fresh directory and `mode=guest`.
Keep the session ID and the selected paths. Starting the owner submits
no work. Competing starts with the same configuration return the same
session, process ID and instance. A fresh process gets a new instance.
The launcher checks the journal against the checkout, file grants and
recording. Readiness times out after ten seconds.

The launcher creates the socket directory with mode 0700 if absent.
Keep it private. Any process running as your user with access to this
socket can control the session. The daemon checks the peer user ID.
Keep [stdio](session-protocol.md) for clients that only need to read.

## Submit one command

Use Python 3 in the same shell. Check both the process and the hello
reply against the saved launch result before submitting work.

```bash
python3 - "$trial/ready.json" "$run/owner.sock" <<'PY'
import json, os, socket, struct, sys

with open(sys.argv[1]) as f:
    owner = json.load(f)

with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(10)
    sock.connect(sys.argv[2])
    peer = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
    pid, uid, _ = struct.unpack("3i", peer)
    if pid != owner["pid"] or uid != os.geteuid():
        raise SystemExit("start again to verify the owner")

    with sock.makefile("rwb") as wire:
        def request(tag, **body):
            wire.write(json.dumps({"id": tag, "body": body}).encode() + b"\n")
            wire.flush()
            reply = json.loads(wire.readline(65536))
            if reply.get("id") != tag or "ok" not in reply:
                raise SystemExit(reply)
            return reply["ok"]

        hello = request("h", op="hello", major=1, minor=0, required=["control"])
        if any(hello[k] != owner[k] for k in ("session", "instance")):
            raise SystemExit("unexpected owner")
        question = "Where does this CLI reject extra arguments, and which test covers it?"
        print(request("a", op="ask", session=owner["session"], command="1", text=question))
PY
"$bin" session receipt "$id" --state-dir "$state" --command 1 --json
"$bin" session show "$id" --state-dir "$state" --json
```

The receipt confirms admission. Repeat `session show` to see the answer
and `finished`. The owner keeps running after the Python process exits.
Repeating the same command ID and body returns the original receipt.
Changing the input under an admitted ID returns `conflict`.

## Reconnect or recover

Use the original checkout, mode, state directory and session ID.

```bash
"$bin" daemon start --session "$id" "${args[@]}" > "$trial/ready.json"
"$bin" session queue "$id" --state-dir "$state" --json
```

If the owner is still running, this checks it again. If it exited, the
new owner recovers the journal before accepting requests. A stale socket
can be removed only under the launch lock after a refused connection
and an ownership and inode check. A timeout leaves the socket alone.

Each connection starts with the [v1 exchange](session-protocol.md#exchange-records).
Require `control` in `hello` to receive the session ID and control access.
Request `receipt` or `verify` too if needed. To [catch up on events](session-protocol.md#catch-up-after-disconnecting),
request `changes` and keep the last applied token across owner restarts.
Use decimal strings without
signs or leading zeros for all IDs and revisions below. Include `session`
on every control request and a new `command` on every new mutation.

| Operation | Additional fields | Result |
| --- | --- | --- |
| `status` | None | Current status, turn or null, and revision. Omit `command` |
| `queued` | None | Get the revision, cursor, and pending IDs in delivery order. Omit `command` |
| `ask` | `text` | Start a turn |
| `steer` | `turn`, `expected`, `text` | Queue guidance for this running turn at the expected revision |
| `follow_up` | `text` | Queue input while a turn runs. Its receipt has no turn yet |
| `follow_up_at` | `turn`, `expected`, `text` | Queue input only for the running turn and revision you observed |
| `stop` | `turn` | Request a stop. Check status again before resuming |
| `resume` | `turn`, `expected` | Resume a held turn at the expected revision |
| `withdraw` | `queued`, `expected` | Remove a queued command by ID at the expected revision |

For checked admission, include `"required":["control","follow_up_at"]` in
`hello`. Take both `turn` and `revision` from one `status` reply and send
that revision as `expected`. Even a new event on the same turn can cause
`conflict`. Review the new status before resubmitting. If negotiation fails,
leave the input unsent. The older `follow_up` can attach to a different turn.

Text must contain a non-whitespace character and fit in 4,096 UTF-8 bytes.
A dropped reply or `unconfirmed` leaves admission unknown. Reconnect and
check the receipt before retrying the exact command. On `conflict`, check
the ID and current revision. On `busy`, check the queue. On `denied` or
`unavailable`, verify the session and owner before continuing.

## Steer a running turn

Steering adds guidance to the current turn. A follow-up starts a new
turn after the answer. Neither command grants approval or cancels work.
The scripted model always returns its recorded response.

For a repeatable trial, start a new owner with `--pause-after-tool`.
Submit the question above and wait for the first tool result in
`session show`. Reconnect with the same Python client. Inside the
`with sock.makefile` block, keep the hello and identity checks and
replace the question and ask lines with these requests.

```python
        session = owner["session"]
        current = request("s", op="status", session=session)
        if current["status"] != "running":
            raise SystemExit(current["status"])
        receipt = request("g", op="steer", session=session, command="2",
                          turn=current["turn"], expected=current["revision"],
                          text="Check the extra argument test too.")
        queue = request("q", op="queued", session=session)
        print(receipt, queue)
```

The paused owner lists `"2"` in `steering`. The `follow_ups` list is empty.
Both lists describe one committed revision and omit the input text.
To remove the instruction before delivery, send `withdraw` with a new
command ID, `queued="2"`, and the queue revision as `expected`.
Otherwise, stop the turn, wait for `held`, and resume at the held
revision. Look for one `steered` event in the session history.

If two clients steer at the same revision, only one new command can
commit. Refresh status before deciding whether the other request still
applies. A lost reply is different. Retry with the original command ID,
turn, expected revision, and text to recover its receipt, even after a
restart. Keep the newer reader for `SteerAt` and `Guided` records.

If a withdrawal changes which instruction would enter a request while
the owner is already rebuilding it, look for `steering_changed`. Check
the [remaining queue](inspect.md#inspect-and-withdraw-queued-input)
before resuming the held turn.

## Stop the owner

Use SIGTERM or SIGINT after verifying the current owner. A saved PID
alone can be stale. The owner closes the listener, lets admitted requests
finish their replies, shuts down the session and removes its own socket.
An interrupted turn can be held or uncertain. Check its status before
taking further action. This endpoint cannot resolve uncertain effects.

Idle exit defaults to 300 seconds. Set `--idle-seconds` from 1 to 86400 at
launch. The owner stays while clients, running work or queued inputs
remain. It serves up to 32 clients and processes one record at a time
per connection. Each read and write has a 30-second timeout.

For a recovery drill, add `--pause-after-tool` to `--new`. After the first
tool result, stop the turn and resume it explicitly, or restart the
owner and inspect the held turn. Launch options do not reconfigure a
running owner. Project scheduling, approvals, hosted access and worker
leases have [separate gates](../planning/daemon.md#delivery-gates).
