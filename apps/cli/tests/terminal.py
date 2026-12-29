"""Shared controlling terminal for the CLI process tests, embedded by Rust."""
import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import termios
import time


def drive_terminal(command, interact, stdin=None, signal_after_interaction=None, *, stall=False):
    master, slave = pty.openpty()
    output = bytearray()
    proc = None

    def resize(cols, rows):
        mark = len(output)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        return mark

    def read_available(timeout):
        if select.select([master], [], [], timeout)[0]:
            output.extend(os.read(master, 65536))

    def expect(label, *patterns, after=0, restored=False):
        deadline = time.monotonic() + 10
        while not all(pattern in output[after:] for pattern in patterns):
            if proc.poll() is not None:
                while select.select([master], [], [], 0)[0]:
                    read_available(0)
                if not restored and all(pattern in output[after:] for pattern in patterns):
                    return
                raise AssertionError(f"exited before {label}: {bytes(output[-8000:])!r}")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError(f"timed out waiting for {label}: {bytes(output[-8000:])!r}")
            read_available(min(0.1, remaining))

        if restored:
            assert proc.poll() is None, f"exited before {label}"
            assert termios.tcgetattr(slave) == original, "terminal attributes were not restored"
        else:
            assert termios.tcgetattr(slave)[3] & (termios.ECHO | termios.ICANON) == 0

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
        proc = subprocess.Popen(
            command, stdin=slave if stdin is None else stdin,
            stdout=slave, stderr=slave, preexec_fn=enter_session, pass_fds=(slave,),
        )
        interact(expect, send, resize)
        if signal_after_interaction is not None:
            proc.send_signal(signal_after_interaction)
        if stall:
            # Wait without draining. The child must release the session and
            # restore the line discipline even when escape sequences can't drain.
            proc.wait(timeout=6)
            assert termios.tcgetattr(slave) == original, "terminal attributes were not restored"
            return proc.returncode, bytes(output)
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
        return proc.returncode, transcript
    finally:
        if proc is not None and proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                proc.kill()
            proc.wait(timeout=3)
        os.close(slave)
        os.close(master)
