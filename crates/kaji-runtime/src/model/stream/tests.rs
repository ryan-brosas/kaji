use super::{
    Assembler,
    Frame::{self, *},
    Terminal, TokenUsage,
};

fn lookup(name: &str, args: &str) -> bool {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Lookup {
        query: String,
    }
    name == "lookup" && serde_json::from_str::<Lookup>(args).is_ok_and(|q| !q.query.is_empty())
}

fn run(frames: impl IntoIterator<Item = Frame<'static>>) -> Result<Terminal, &'static str> {
    let mut assembler = Assembler::new(7);
    for f in frames {
        assembler.push(7, f)?;
    }
    assembler.eof(lookup)
}

#[test]
fn text_and_argument_splits_preserve_complete_unicode() {
    let raw = r#"{"query":"café ☕"}"#.as_bytes();
    for at in 0..=raw.len() {
        let mut a = Assembler::new(7);
        a.push(7, Start(0, "a", "lookup")).unwrap();
        let mut display = String::new();
        for part in [&raw[..at], &raw[at..]] {
            display.push_str(a.push(7, Text(part)).unwrap().unwrap_or_default());
            assert_eq!(a.push(7, Delta(0, part)), Ok(None));
        }
        assert_eq!(a.push(7, End(0)), Ok(None));
        assert_eq!(a.push(7, Finish), Ok(None));
        let terminal = a.eof(lookup).unwrap();
        assert_eq!(display.as_bytes(), raw);
        assert_eq!(terminal.text, display);
        assert_eq!(terminal.calls[0].arguments.as_bytes(), raw);
        assert_eq!(terminal.usage, None);
    }
}

#[test]
fn interleaved_calls_wait_for_the_complete_stream_and_keep_slot_order() {
    let mut a = Assembler::new(7);
    for frame in [
        Start(1, "b", "lookup"),
        Start(0, "a", "lookup"),
        Delta(0, br#"{"query":"#),
        Delta(1, br#"{"query":"second"}"#),
        End(1),
        Delta(0, br#""first"}"#),
        End(0),
        Usage(TokenUsage(45, 13, None)),
        Finish,
    ] {
        assert_eq!(a.push(7, frame), Ok(None));
    }
    assert_eq!(a.push(6, Interrupted), Ok(None));
    let terminal = a.eof(lookup).unwrap();
    assert_eq!(terminal.usage.map(|u| u.totals()), Some((45, 13)));
    assert_eq!(terminal.calls[0].wire_id, "a");
    assert_eq!(terminal.calls[1].wire_id, "b");
    assert_eq!(terminal.calls[0].arguments, r#"{"query":"first"}"#);
}

#[test]
fn one_bad_sibling_prevents_the_entire_batch() {
    for bad in [
        br#"{"query":42}"#.as_slice(),
        br#"{"query":"ok","extra":1}"#,
        br#"{"query":"x","qu\u0065ry":"y"}"#,
        br#"{"query":"unfinished"#,
        b"{}{}",
        b"[]",
        b"\xff",
    ] {
        assert!(
            run([
                Start(0, "a", "lookup"),
                Delta(0, br#"{"query":"ok"}"#),
                End(0),
                Start(1, "b", "lookup"),
                Delta(1, bad),
                End(1),
                Finish
            ])
            .is_err()
        );
    }
    assert!(
        run([
            Start(0, "a", "unregistered"),
            Delta(0, br#"{"query":"x"}"#),
            End(0),
            Finish
        ])
        .is_err()
    );
    assert!(!super::arguments::valid(
        "lookup",
        r#"{"x":[{"a":1,"a":2}]}"#
    ));
}

#[test]
fn terminal_and_accounting_are_single_use() {
    assert!(run([Finish]).is_err());
    assert!(run([Text(b"ok"), Finish, Finish]).is_err());
    assert!(run([Text(b"ok"), Finish, Text(b"late")]).is_err());
    assert!(run([Text(b"\xc3"), Finish]).is_err());
    assert!(run([Text(b"\xff"), Finish]).is_err());
    assert!(run([Text(b"ok"), Usage(TokenUsage(u64::MAX, 1, None)), Finish]).is_err());
    let mut a = Assembler::new(7);
    a.push(7, Usage(TokenUsage(20, 3, None))).unwrap();
    assert!(a.push(7, Usage(TokenUsage(20, 4, None))).is_err());
    assert_eq!(a.usage(), Some(TokenUsage(20, 3, None)));
    assert!(a.push(7, Finish).is_err());
    assert!(a.eof(lookup).is_err());
}

#[test]
fn interruption_after_complete_arguments_never_releases_a_call() {
    for tail in [None, Some(Interrupted), Some(Finish)] {
        let mut a = Assembler::new(7);
        a.push(7, Start(0, "a", "lookup")).unwrap();
        a.push(7, Delta(0, br#"{"query":"ok"}"#)).unwrap();
        if let Some(frame) = tail {
            let _ = a.push(7, frame);
        }
        assert!(a.eof(lookup).is_err());
    }
    assert!(
        run([
            Start(0, "a", "lookup"),
            Delta(0, br#"{"query":"ok"}"#),
            End(0),
            Interrupted
        ])
        .is_err()
    );
    assert!(
        run([
            Start(0, "a", "lookup"),
            Delta(0, br#"{"query":"ok"}"#),
            End(0)
        ])
        .is_err()
    );
}

#[test]
fn invalid_transitions_and_duplicate_ids_are_terminal() {
    for frame in [
        Start(1, "a", "lookup"),
        Start(0, "other", "lookup"),
        End(1),
        Delta(1, b"x"),
        Start(1, "", "lookup"),
        Start(4, "b", "lookup"),
    ] {
        let mut a = Assembler::new(7);
        a.push(7, Start(0, "a", "lookup")).unwrap();
        assert!(a.push(7, frame).is_err());
        assert!(a.push(7, Finish).is_err());
    }
    assert!(
        run([
            Start(1, "a", "lookup"),
            Delta(1, br#"{"query":"x"}"#),
            End(1),
            Finish
        ])
        .is_err()
    );
    for frame in [End(0), Delta(0, b"x")] {
        assert!(run([Start(0, "a", "lookup"), End(0), frame, Finish]).is_err());
    }
}

#[test]
fn accumulated_bytes_and_call_count_are_bounded() {
    let mut a = Assembler::new(7);
    a.push(7, Text("é".repeat(32768).as_bytes())).unwrap();
    assert!(a.push(7, Text(b"x")).is_err());

    let mut a = Assembler::new(7);
    a.push(7, Start(0, &"é".repeat(128), "lookup")).unwrap();
    for _ in 0..2 {
        a.push(7, Delta(0, &[b'x'; 512])).unwrap();
    }
    assert!(a.push(7, Delta(0, b"x")).is_err());
    let mut a = Assembler::new(7);
    assert!(a.push(7, Start(0, &"é".repeat(129), "lookup")).is_err());

    let mut a = Assembler::new(7);
    for i in 0..4 {
        a.push(7, Start(i, &i.to_string(), "lookup")).unwrap();
        a.push(7, Delta(i, br#"{"query":"x"}"#)).unwrap();
        a.push(7, End(i)).unwrap();
    }
    a.push(7, Finish).unwrap();
    assert_eq!(a.eof(lookup).unwrap().calls.len(), 4);
}

#[test]
fn program_envelope_and_decoded_source_have_independent_limits() {
    for n in [8192, 8193] {
        let mut a = Assembler::new(7);
        let raw = format!(r#"{{"source":"{}"}}"#, r#"\u0061"#.repeat(n));
        a.push(7, Start(0, "a", "fabric_exec")).unwrap();
        a.push(7, Delta(0, raw.as_bytes())).unwrap();
        a.push(7, End(0)).unwrap();
        a.push(7, Finish).unwrap();
        assert_eq!(a.eof(|_, _| true).is_ok(), n == 8192);
    }
    let mut a = Assembler::new(7);
    a.push(7, Start(0, "a", "fabric_exec")).unwrap();
    assert!(a.push(7, Delta(0, &[b'x'; 65537])).is_err());
}
