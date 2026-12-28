import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import time


binary, session, input_path = sys.argv[1:]
with open(input_path, encoding="utf-8") as source:
    cursors = json.load(source)

command = [binary, "session", "inspector", session, "--state-dir", "state"]
with open(input_path, "rb") as source:
    report = json.loads(subprocess.check_output(command + ["--json"], stdin=source, timeout=10))["report"]
trace = report["trace"].encode()


def exercise(action):
    master, slave = pty.openpty()
    output = bytearray()
    proc = None

    def resize(cols, rows):
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def read_available(timeout):
        if select.select([master], [], [], timeout)[0]:
            output.extend(os.read(master, 65536))

    def expect(label, *patterns, after=0):
        deadline = time.monotonic() + 10
        while not all(pattern in output[after:] for pattern in patterns):
            if proc.poll() is not None:
                while select.select([master], [], [], 0)[0]:
                    read_available(0)
                if all(pattern in output[after:] for pattern in patterns):
                    return
                raise AssertionError(f"exited before {label}: {bytes(output[-8000:])!r}")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError(f"timed out waiting for {label}: {bytes(output[-8000:])!r}")
            read_available(min(0.1, remaining))

    def send(data):
        mark = len(output)
        os.write(master, data)
        return mark

    def enter_session():
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    try:
        resize(80, 24)
        original = termios.tcgetattr(slave)
        with open(input_path, "rb") as source:
            proc = subprocess.Popen(
                command,
                stdin=source,
                stdout=slave,
                stderr=slave,
                preexec_fn=enter_session,
                pass_fds=(slave,),
            )

        expect("initial list", b"Inspector", b"> 1", b"Esc quit  Ctrl-C quit")
        assert termios.tcgetattr(slave)[3] & (termios.ECHO | termios.ICANON) == 0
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

            mark = len(output)
            resize(20, 5)
            expect("small-terminal warning", b"Resize", after=mark)
            for width, height in [(48, 14), (80, 24), (140, 40)]:
                mark = len(output)
                resize(width, height)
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

        deadline = time.monotonic() + 10
        while proc.poll() is None and time.monotonic() < deadline:
            read_available(0.1)
        if proc.poll() is None:
            raise AssertionError(f"timed out waiting for exit: {bytes(output[-8000:])!r}")
        while select.select([master], [], [], 0)[0]:
            read_available(0)
        assert termios.tcgetattr(slave) == original, "terminal attributes were not restored"

        transcript = bytes(output)
        for sequence in [b"?1049h", b"?25l", b"?2004h", b"?2004l", b"?25h", b"?1049l"]:
            assert b"\x1b[" + sequence in transcript, (sequence, transcript)
        footer = transcript.rsplit(b"\x1b[?1049l", 1)[1]
        assert all(cursor.encode() not in transcript for cursor in cursors), "cursor leaked"
        if action == "missing":
            assert proc.returncode == 1 and b"Event 1" not in transcript, transcript
            assert b"kaji: " in footer and trace not in footer, footer
        else:
            assert proc.returncode == 0, (proc.returncode, footer)
            assert footer.splitlines() == [b"Repeated IDs (2)  [1, 3]", b"Trace " + trace], footer
    finally:
        if proc is not None and proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                proc.kill()
            proc.wait(timeout=3)
        if action == "missing" and os.path.exists("moved"):
            os.rename("moved", "state")
        os.close(slave)
        os.close(master)


exercise("expand")
exercise("interrupt")
exercise("missing")
