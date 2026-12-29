import json
import re
import sys

binary, base, mode, question = sys.argv[1:]


def command(state):
    return [
        binary, "ask", "--guide", question, "--state-dir", state,
        "--profile", "scripted", "--mode", mode, "--pause-after-tool",
    ]


# Check each redirection while the other stream is a controlling terminal.
for redirected in ["stdin", "stdout"]:
    state = os.path.join(base, f"{mode}-{redirected}")
    master, slave = pty.openpty()

    def enter_session():
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    proc = subprocess.Popen(
        command(state),
        stdin=subprocess.DEVNULL if redirected == "stdin" else slave,
        stdout=subprocess.PIPE if redirected == "stdout" else slave,
        stderr=subprocess.PIPE, preexec_fn=enter_session, pass_fds=(slave,),
    )
    try:
        out, err = proc.communicate(timeout=10)
        assert proc.returncode == 1 and b"guide needs an interactive terminal" in err, (out, err)
        assert not out and not os.path.exists(state), (out, state)
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(timeout=3)
        os.close(slave)
        os.close(master)

complete = command(os.path.join(base, f"{mode}-complete"))
complete.remove("--pause-after-tool")
status, transcript = drive_terminal(complete, lambda expect, send, resize: None)
assert status == 0, (status, transcript)
assert transcript.count(b"\x1b[?1049h") == transcript.count(b"\x1b[?1049l") == 1
footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
assert footer.count(b"Answer  ") == footer.count(b"  finished  revision ") == 1, footer

state = os.path.join(base, f"{mode}-guide")
first = b"PRIVATE_GUIDE_FIRST"
second = b"PRIVATE_GUIDE_SECOND"


def interact(expect, send, resize):
    expect(
        "guide and first settlement", f"Guide  {mode}".encode(), b"Enter steer",
        b"Ctrl-U withdraw", b"Ctrl-C stop", b"Tool settled",
    )
    mark = send(first + b"\r")
    expect("first queued", b"Queued steer ", b"Steering 1", after=mark)
    mark = send(second + b"\r")
    expect("second queued", b"Queued steer ", b"Steering 2", after=mark)
    mark = send(b"\x15")
    expect("newest withdrawn", b"Withdrawn ", b"Steering 1", after=mark)
    send(b"\x03")


status, transcript = drive_terminal(command(state), interact)
assert status == 130, (status, transcript)
assert transcript.count(b"\x1b[?1049h") == transcript.count(b"\x1b[?1049l") == 1
footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
assert b"Stopped" in footer and first not in footer and second not in footer, footer
opened = re.search(rb"Session (\d+)  Command (\d+)", transcript)
assert opened, transcript
queued = list(dict.fromkeys(re.findall(rb"Queued steer (\d+)", transcript)))
withdrawn = set(re.findall(rb"Withdrawn (\d+)", transcript))
assert len(queued) == 2 and withdrawn == {queued[1]}, (queued, withdrawn, transcript)

compose_state = os.path.join(base, f"{mode}-compose-guide-signal")
unsent = b"PRIVATE_GUIDE_UNSENT"
compose_command = [
    binary, "ask", "--compose", "--guide", "--state-dir", compose_state,
    "--profile", "scripted", "--mode", mode, "--pause-after-tool",
]


def compose_and_interrupt(expect, send, resize):
    expect("composer", f"Compose  scripted  {mode}".encode(), b"Enter send")
    mark = send(b"\x1b[200~" + question.encode() + b"\x1b[201~")
    expect("composed question", b"covers it?|", after=mark)
    send(b"\r")
    expect("guided settlement", f"Guide  {mode}".encode(), b"Tool settled")
    mark = send(unsent)
    expect("unsent guidance", unsent + b"|", after=mark)
    mark = resize(70, 20)
    expect("resized unsent guidance", f"Guide  {mode}".encode(), unsent + b"|", after=mark)


compose_status, compose_transcript = drive_terminal(
    compose_command, compose_and_interrupt, signal_after_interaction=signal.SIGINT,
)
assert compose_status == 130, (compose_status, compose_transcript)
assert compose_transcript.count(b"\x1b[?1049h") == compose_transcript.count(b"\x1b[?1049l") == 2
compose_footer = compose_transcript.rsplit(b"\x1b[?1049l", 1)[1]
assert b"Stopped" in compose_footer and unsent not in compose_footer, compose_footer
compose_opened = re.search(rb"Session (\d+)  Command (\d+)", compose_transcript)
assert compose_opened, compose_transcript


def session_records(action):
    result = subprocess.run(
        [binary, "session", action, compose_opened[1].decode(), "--state-dir", compose_state, "--json"],
        capture_output=True, timeout=10,
    )
    assert result.returncode == 0 and unsent not in result.stdout + result.stderr, result
    return [json.loads(line) for line in result.stdout.splitlines()]


assert session_records("show")[-1]["payload"]["status"] == "held"
assert session_records("queue")[0]["payload"] == {"steering": [], "follow_ups": []}
compose_history = session_records("history")
assert sum(row["kind"] == "accepted" for row in compose_history) == 2
assert not any(row["kind"] in ["steered", "withdrawn", "answer"] for row in compose_history)

if mode == "guest":
    def stall_output(expect, send, resize):
        expect("active screen", b"Guide  guest", b"Tool settled")
        send(b"x" * 512)

    stalled_state = os.path.join(base, "stalled-guide")
    code, screen = drive_terminal(command(stalled_state), stall_output, stall=True)
    assert code == 1, code
    stalled_id = re.search(rb"Session (\d+)  Command", screen)[1].decode()
    result = subprocess.run(
        [binary, "session", "show", stalled_id, "--state-dir", stalled_state, "--json"],
        capture_output=True, timeout=10, check=True,
    )
    assert json.loads(result.stdout.splitlines()[-1])["payload"]["status"] == "held"

print(json.dumps({"session": opened[1].decode(), "first": queued[0].decode(), "second": queued[1].decode()}))
