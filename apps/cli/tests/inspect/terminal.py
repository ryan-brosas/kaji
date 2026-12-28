import json
import sys

binary, session, input_path = sys.argv[1:]
with open(input_path, encoding="utf-8") as source:
    cursors = json.load(source)

command = [binary, "session", "inspector", session, "--state-dir", "state"]
with open(input_path, "rb") as source:
    report = json.loads(subprocess.check_output(command + ["--json"], stdin=source, timeout=10))["report"]
trace = report["trace"].encode()


def exercise(action):
    def interact(expect, send, resize):
        expect("initial list", b"Inspector", b"> 1", b"Esc quit  Ctrl-C quit")
        if action == "expand":
            mark = send(b"\x1b[B")
            expect("second repeated ID", b"> 3", b"Esc quit  Ctrl-C quit", after=mark)
            mark = send(b"\r")
            expect(
                "event detail", b"Event 3", b"Kind:", trace, b"Observations:", b"3, 4",
                b"Ctrl-C quit", after=mark,
            )
            mark = send(b"\x1b")
            expect("restored selection", b"> 3", b"Esc quit  Ctrl-C quit", after=mark)

            mark = resize(20, 5)
            expect("small-terminal warning", b"Resize", after=mark)
            for width, height in [(48, 14), (80, 24), (140, 40)]:
                mark = resize(width, height)
                expect(f"list at {width} columns", b"> 3", b"Esc quit  Ctrl-C quit", after=mark)

            # An arrow embedded in a bracketed paste must not move the selection.
            mark = send(b"\x1b[200~\x1b[A\x1b[201~")
            expect("selection after paste", b"> 3", b"Esc quit  Ctrl-C quit", after=mark)
            mark = send(b"\r")
            expect(
                "detail after paste", b"Event 3", b"Kind:", b"3, 4", b"Ctrl-C quit",
                after=mark,
            )
            send(b"\x1bOQ")  # F2 while the detail panel is focused.
        elif action == "missing":
            os.rename("state", "moved")
            send(b"\r")
        else:
            send(b"\x03")

    try:
        with open(input_path, "rb") as source:
            status, transcript = drive_terminal(command, interact, source)
        footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
        assert all(cursor.encode() not in transcript for cursor in cursors), "cursor leaked"
        if action == "missing":
            assert status == 1 and b"Event 1" not in transcript, transcript
            assert b"kaji: " in footer and trace not in footer, footer
        else:
            assert status == 0, (status, footer)
            assert footer.splitlines() == [b"Repeated IDs (2)  [1, 3]", b"Trace " + trace], footer
    finally:
        if action == "missing" and os.path.exists("moved"):
            os.rename("moved", "state")


exercise("expand")
exercise("interrupt")
exercise("missing")
