import json
import re
import sys

binary, base, mode, question, answer = sys.argv[1:]


def command(state):
    return [
        binary, "ask", "--compose", "--state-dir", state,
        "--mode", mode, "--profile", "scripted",
    ]


def initial(expect):
    expect(
        "empty composer", f"Compose  scripted  {mode}".encode(),
        b"Enter send", b"Esc cancel", b"0/2048 bytes",
    )


def cancel(name, key, dirty, reset=False):
    state = os.path.join(base, f"{mode}-{name}-{dirty}-{reset}")
    assert not os.path.exists(state)

    def interact(expect, send, resize):
        initial(expect)
        if dirty:
            mark = send(b"mistake")
            expect("dirty draft", b"mistake|", after=mark)
            mark = send(key)
            expect("confirm discard", b"Discard draft?", after=mark)
            assert not os.path.exists(state)
            if reset:
                mark = send(b"!")
                expect("edit after confirmation", b"mistake!|", after=mark)
                mark = send(key)
                expect("confirm discard after edit", b"mistake!|", b"Discard draft?", after=mark)
                assert not os.path.exists(state)
        send(key)

    status, transcript = drive_terminal(command(state), interact)
    assert status == 0, (name, dirty, status, transcript)
    assert (b"Discard draft?" in transcript) == dirty
    assert b"Session " not in transcript.rsplit(b"\x1b[?1049l", 1)[1]
    assert not os.path.exists(state), state


for name, key in [("interrupt", b"\x03"), ("escape", b"\x1b")]:
    for dirty in [False, True]:
        cancel(name, key, dirty)
    cancel(name, key, True, reset=True)

state = os.path.join(base, f"{mode}-signal-interrupt")
assert not os.path.exists(state)


def interrupt_idle(expect, send, resize):
    initial(expect)
    mark = send(b"unsent draft")
    expect(
        "visible unsent draft", b"unsent draft|", b"12/2048 bytes",
        b"Enter send   Esc cancel   Ctrl-Z undo", after=mark,
    )
    assert not os.path.exists(state)
    time.sleep(0.1)


status, transcript = drive_terminal(
    command(state), interrupt_idle, signal_after_interaction=signal.SIGINT,
)
assert status == 130, (status, transcript)
footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
assert b"Session " not in footer, footer
assert b"unsent draft" not in footer, footer
assert not os.path.exists(state), state

state = os.path.join(base, f"{mode}-submitted")
assert not os.path.exists(state)


def edit_and_submit(expect, send, resize):
    initial(expect)
    for size in [(47, 14), (48, 13)]:
        mark = resize(*size)
        expect("small terminal", b"Resize", after=mark)
        mark = resize(80, 24)
        expect("restored editor", b"Compose", b"0/2048 bytes", after=mark)

    unknown = b"This question has no recording?"
    mark = send(unknown)
    expect("unknown question", unknown + b"|", after=mark)
    mark = send(b"\r")
    expect("unknown question denied", unknown + b"|", b"No recording for this question", after=mark)
    assert not os.path.exists(state), "unknown question started a session"
    mark = send(b"\x7f" * len(unknown))
    expect("cleared unknown question", b"0/2048 bytes", after=mark)

    for bad in [b"bad\nline", b"bad\x03control"]:
        mark = send(b"\x1b[200~" + bad + b"\x1b[201~")
        expect("rejected paste", b"Paste rejected", b"0/2048 bytes", after=mark)
        assert not os.path.exists(state)

    for keys, expected in [
        (b"abxc", b"abxc|"),
        (b"\x1b[200~oops\x1b[201~", b"abxcoops|"),
        (b"\x1a", b"abxc|"),
        (b"\x1b[D\x1b[D", b"ab|xc"),
        (b"\x1b[3~", b"ab|c"),
        (b"\x1b[C", b"abc|"),
        (b"\x7f", b"ab|"),
        (b"\x1b[H", b"|ab"),
        (b"X", b"X|ab"),
        (b"\x1b[F", b"Xab|"),
        (b"\x1b[H\x1b[3~\x1b[3~\x1b[3~", b"0/2048 bytes"),
    ]:
        mark = send(keys)
        expect("edited draft", expected, after=mark)

    mark = send(b"\x1b[200~" + question.encode() + b"\x1b[201~")
    expect(
        "pasted question", b"covers it?|", f"{len(question.encode())}/2048 bytes".encode(),
        after=mark,
    )
    assert not os.path.exists(state), "paste submitted the draft"
    send(b"\r")


status, transcript = drive_terminal(command(state), edit_and_submit)
assert status == 0, (status, transcript)
assert transcript.count(b"\x1b[?1049h") == transcript.count(b"\x1b[?1049l") == 1
footer = transcript.split(b"\x1b[?1049l", 1)[1]
assert footer.count(b"Accepted command ") == 1, footer
assert footer.count(b"Answer  ") == 1 and answer.encode() in footer, footer
opening = re.search(rb"Session (\d+)  Command (\d+)", footer)
assert opening, footer
records = subprocess.check_output(
    [binary, "session", "history", opening.group(1).decode(), "--state-dir", state, "--json"],
    timeout=10,
)
rows = [json.loads(line) for line in records.splitlines()]
assert sum(row["kind"] == "accepted" for row in rows) == 1
assert [row["payload"]["text"] for row in rows if row["kind"] == "answer"] == [answer]
print(opening.group(1).decode("ascii"))

state = os.path.join(base, f"{mode}-interrupted")
assert not os.path.exists(state)


def submit_and_wait(expect, send, resize):
    initial(expect)
    mark = send(b"\x1b[200~" + question.encode() + b"\x1b[201~")
    expect("pasted question", b"covers it?|", after=mark)
    mark = send(b"\r")
    settlement = b"Guest operation 0 settled" if mode == "guest" else b"Saved evidence ["
    expect("first settlement", b"\x1b[?1049l", settlement, after=mark, restored=True)


status, transcript = drive_terminal(
    command(state) + ["--pause-after-tool"], submit_and_wait,
    signal_after_interaction=signal.SIGINT,
)
assert status == 130, (status, transcript)
footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
opening = re.search(rb"Session (\d+)  Command (\d+)", footer)
assert opening, footer
assert b"Stopped  Resume with kaji resume " + opening.group(1) in footer.splitlines(), footer
assert b"Answer  " not in footer, footer
print(opening.group(1).decode("ascii"))
