import sys

binary, board, board_id, request = sys.argv[1:]
command = [binary, "team", "view", board, board_id]


def navigate(expect, send, resize):
    expect("initial tasks", b"Team", b"Tasks", b"rev 2", b"> alpha")
    mark = resize(20, 5)
    expect("undersized terminal", b"Resize", after=mark)
    mark = resize(48, 14)
    expect("first resize", b"Tasks", b"> alpha", after=mark)
    mark = send(b"\x1bOQ")
    expect("actors", b"Actors", after=mark)
    mark = send(b"\x1bOR")
    expect("tasks", b"Tasks", b"> alpha", after=mark)
    mark = send(b"\x1b[B")
    expect("second task", b"> zeta", after=mark)
    mark = send(b"\x1b[200~\x1b[A\x1b[201~")
    expect("paste ignored", b"> zeta", after=mark)
    mark = send(b"\r")
    expect("task detail", b"Task zeta", b"Status: Ready", b"Owner: -", b"Offer: -", after=mark)
    receipt = subprocess.check_output(
        [binary, "team", "send", board, request], timeout=10
    )
    sys.stdout.buffer.write(receipt)
    mark = send(b"r")
    expect("refreshed offer", b"rev 3", b"Task zeta", b"Offer: ada", after=mark)
    mark = send(b"\x1b")
    expect("back to tasks", b"Tasks", b"> zeta", after=mark)
    for width, height in [(80, 24), (140, 35)]:
        mark = resize(width, height)
        expect(f"tasks at {width}x{height}", b"Team", b"rev 3", b"> zeta", after=mark)
    send(b"\x1b")


def interrupt(expect, send, resize):
    expect("reopened board", b"rev 3", b"> alpha")
    send(b"\x03")


def remove_board(expect, send, resize):
    expect("opened board", b"rev 3", b"> alpha")
    os.rename(board, "moved")
    send(b"r")


for action in (navigate, interrupt, remove_board):
    try:
        status, transcript = drive_terminal(command, action)
        assert status == (1 if action == remove_board else 0), transcript
        assert b"PRIVATE_MESSAGE_SENTINEL" not in transcript
    finally:
        if os.path.exists("moved"):
            os.rename("moved", board)
