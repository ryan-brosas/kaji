use super::{
    Error, Intent, Invocation, Message, PAGES, RESPONSE, Receipt, exchange, open_files, receive,
    send,
};
use std::{fs, io::Write, net::Shutdown, os::unix::net::UnixStream, thread};

fn fixture() -> (tempfile::TempDir, Invocation) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("input.txt"), "needle before\n").unwrap();
    let image = Invocation::bind(
        r#"{ kaji.grep("needle").await?; kaji.grep("other").await?; Ok(true) }"#,
        Default::default(),
    )
    .unwrap();
    (root, image)
}

fn intent(ordinal: u32, name: &str) -> Intent {
    Intent {
        ordinal,
        name: name.into(),
        arguments: r#"{"query":"needle"}"#.into(),
    }
}

fn frame(message: &Message) -> Vec<u8> {
    let body = serde_json::to_vec(message).unwrap();
    let mut bytes = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

#[test]
fn malformed_frames_are_rejected_before_host_dispatch() {
    let (root, invocation) = fixture();
    assert!(invocation.image.cost.children >= 2);
    let mut truncated = 10u32.to_be_bytes().to_vec();
    truncated.extend_from_slice(b"{");
    let mut trailing = frame(&Message::Done(Ok(serde_json::json!(true))));
    trailing.push(0);
    let cases = [
        ("oversized", u32::MAX.to_be_bytes().to_vec()),
        ("truncated", truncated),
        (
            "out of sequence",
            frame(&Message::Waiting(vec![intent(1, "grep")])),
        ),
        (
            "repeated ordinal",
            frame(&Message::Waiting(vec![
                intent(0, "grep"),
                intent(0, "grep"),
            ])),
        ),
        (
            "unsupported action",
            frame(&Message::Waiting(vec![intent(0, "shell")])),
        ),
        (
            "different operation",
            frame(&Message::Waiting(vec![Intent {
                ordinal: 0,
                name: "find".into(),
                arguments: r#"{"glob":"**"}"#.into(),
            }])),
        ),
        ("trailing data", trailing),
    ];

    for (case, bytes) in cases {
        let (mut inspector, _) = open_files(root.path(), vec!["input.txt".into()]).unwrap();
        let (mut host, mut worker) = UnixStream::pair().unwrap();
        worker.write_all(&bytes).unwrap();
        worker.shutdown(Shutdown::Write).unwrap();
        let result = exchange(&invocation.image, &mut inspector, &mut host, || Ok(()));
        assert!(
            matches!(result, Err(Error::Runtime("guest_worker_protocol"))),
            "{case}: {result:?}"
        );
        assert_eq!(inspector.calls(), 0, "{case}");
        assert_eq!(inspector.bytes_read(), 0, "{case}");
    }
}

#[test]
fn changed_file_revokes_a_successful_grep_receipt_before_done() {
    let (root, invocation) = fixture();
    let path = root.path().join("input.txt");
    let (mut inspector, _) = open_files(root.path(), vec!["input.txt".into()]).unwrap();
    let (mut host, mut worker) = UnixStream::pair().unwrap();

    let result = thread::scope(|scope| {
        let peer = scope.spawn(move || {
            send(
                &mut worker,
                &Message::Waiting(vec![intent(0, "grep")]),
                RESPONSE,
            )
            .unwrap();
            let replies: Vec<(u32, Receipt)> = receive(&mut worker, PAGES).unwrap();
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].0, 0);
            let page = replies[0].1.as_ref().unwrap();
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0].path, "input.txt");

            fs::write(path, "different content\n").unwrap();
            send(
                &mut worker,
                &Message::Done(Ok(serde_json::json!(true))),
                RESPONSE,
            )
            .unwrap();
        });
        let result = exchange(&invocation.image, &mut inspector, &mut host, || Ok(()));
        drop(host);
        peer.join().unwrap();
        result
    });
    assert!(
        matches!(result, Err(Error::Runtime("guest_evidence_revoked"))),
        "{result:?}"
    );
    assert_eq!(inspector.calls(), 1);
}
