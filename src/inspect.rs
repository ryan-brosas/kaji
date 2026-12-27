//! The CLI owns process resources. Only the session owner may advance a turn.
mod output;
mod scripted;

use crate::render::Renderer;
use kaji_runtime::session::*;
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const OPENING: &str = "Where does this CLI reject extra arguments, and which test covers it?";
const USAGE:&str="Usage: kaji ask --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json] QUESTION
       kaji session show ID --state-dir DIR [--json]
       kaji session history ID --state-dir DIR [--after CURSOR] [--compact] [--json]
       kaji resume ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json]
Repeat --file to replace the default src/main.rs and tests/cli.rs grants.
Zro guest navigation accepts only 1–8 Rust (.rs) files.
Use a separate private state directory per session, outside the checkout.
Scripted and Zro asks support --pause-after-tool. Resume other recordings with --case QUESTION.
DeepSeek requires an approved KAJI_DEEPSEEK_PROFILE and KAJI_DEEPSEEK_API_KEY.
Zro requires an approved KAJI_ZRO_PROFILE and KAJI_ZRO_API_KEY.";

#[derive(Default)]
struct History {
    after: Option<Cursor>,
    compact: bool,
}

struct Args<'a> {
    history: Option<History>,
    state: PathBuf,
    files: Vec<String>,
    id: Option<SessionId>,
    question: Option<&'a str>,
    profile: Option<&'a str>,
    case: Option<&'a str>,
    guest: bool,
    json: bool,
    pause: bool,
}

fn parse(args: &[OsString]) -> Option<Args<'_>> {
    let mut words = args.iter().map(|s| s.to_str());
    let command = words.next()??;
    let mut history = None;
    let id = match command {
        "ask" => None,
        "session" => {
            match words.next()?? {
                "history" => history = Some(History::default()),
                "show" => {}
                _ => return None,
            }
            Some(words.next()??.parse().ok()?)
        }
        "resume" => Some(words.next()??.parse().ok()?),
        _ => return None,
    };
    let (mut state, mut profile, mut case, mut mode, mut question) = (None, None, None, None, None);
    let mut files = Vec::new();
    let (mut json, mut pause) = (false, false);
    while let Some(word) = words.next() {
        match word? {
            "--state-dir" if state.is_none() => state = Some(PathBuf::from(words.next()??)),
            "--file" if command != "session" && files.len() < 32 => {
                files.push(words.next()??.to_owned())
            }
            "--json" if !json => json = true,
            "--after" if history.as_ref()?.after.is_none() => {
                history.as_mut()?.after = Some(words.next()??.parse().ok()?);
            }
            "--compact" if !history.as_ref()?.compact => history.as_mut()?.compact = true,
            "--profile" if profile.is_none() && command != "session" => {
                profile = Some(words.next()??)
            }
            "--mode" if mode.is_none() && command != "session" => mode = Some(words.next()??),
            "--pause-after-tool" if !pause && command == "ask" => pause = true,
            "--case" if case.is_none() && command == "resume" => case = Some(words.next()??),
            q if !q.starts_with('-')
                && command == "ask"
                && question.is_none()
                && !q.trim().is_empty() =>
            {
                question = Some(q)
            }
            _ => return None,
        }
    }
    if command == "ask" && question.is_none() {
        return None;
    }
    if command != "session" && !matches!(profile, Some("scripted" | "deepseek" | "zro")) {
        return None;
    }
    if (case.is_some() && profile != Some("scripted"))
        || (pause && !matches!(profile, Some("scripted" | "zro")))
    {
        return None;
    }
    let guest = match mode.unwrap_or("direct") {
        "direct" => false,
        "guest" => true,
        _ => return None,
    };
    let state = std::path::absolute(state?).ok()?;
    if files.is_empty() {
        files = vec!["src/main.rs".into(), "tests/cli.rs".into()];
    } else {
        kaji_runtime::program::validate_files(&files).ok()?;
    }
    Some(Args {
        history,
        state,
        files,
        id,
        question,
        profile,
        case,
        guest,
        json,
        pause,
    })
}

pub fn run(words: &[OsString]) -> ExitCode {
    if words.len() == 2 && words[1] == "--help" {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some(args) = parse(words) else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| rt.block_on(execute(args)));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("kaji: {e}");
            if matches!(e.downcast_ref::<Error>(), Some(Error::Unconfirmed)) {
                3.into()
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn live_options(variable: &str, guest: bool) -> Result<DeepSeekOptions> {
    let raw = env::var(variable).map_err(|_| format!("missing {variable}"))?;
    let options: DeepSeekOptions =
        serde_json::from_str(&raw).map_err(|_| format!("invalid {variable}"))?;
    if options.guest != guest {
        return Err("mode differs from approved profile".into());
    }
    Ok(options)
}

async fn execute(args: Args<'_>) -> Result<u8> {
    if let Some(id) = args.id {
        if let Some(history) = args.history {
            let page = Session::history(args.state, id, history.after).await?;
            Renderer::new(output::stdout()?, args.json, id).history(&page, history.compact)?;
            return Ok(0);
        }
        let view = Session::inspect(args.state.clone(), id).await?;
        if args.profile.is_none()
            || matches!(view.status, Status::Finished(_) | Status::Uncertain(_))
        {
            Renderer::new(output::stdout()?, args.json, id).snapshot(&view)?;
            return Ok(
                if args.profile.is_some() && matches!(view.status, Status::Uncertain(_)) {
                    3
                } else {
                    0
                },
            );
        }
    }
    // The Zro guest opening is a single unpaged Rust listing. A ninth
    // file exceeds Find's guest bound before navigation can begin.
    if args.profile == Some("zro")
        && args.guest
        && (args.files.len() > 8 || args.files.iter().any(|s| !s.ends_with(".rs")))
    {
        return Err("Zro guest navigation requires 1–8 Rust (.rs) files".into());
    }
    let profile = match args.profile {
        Some("scripted") => {
            scripted::recording(args.question.or(args.case).unwrap_or(OPENING), args.guest)
                .ok_or("unsupported scripted question")?
        }
        Some("deepseek") => {
            ModelProfile::DeepSeek(live_options("KAJI_DEEPSEEK_PROFILE", args.guest)?)
        }
        Some("zro") => ModelProfile::Zro(live_options("KAJI_ZRO_PROFILE", args.guest)?),
        _ => return Err(Error::Denied.into()),
    };
    let session = Session::open(OpenOptions {
        root: env::current_dir()?,
        allow_directories: false,
        state_dir: args.state,
        allowed: args.files,
        target: args.id.map_or(Target::New, Target::Existing),
        profile,
        pause_after_tool: args.pause,
    })
    .await?;
    let result = drive(&session, args.json, args.question).await;
    session.shutdown().await?;
    result
}

async fn drive(session: &Session, json: bool, question: Option<&str>) -> Result<u8> {
    let handle = session.handle();
    let view = handle.snapshot().await?;
    let mut output = Renderer::new(output::stdout()?, json, session.id());
    let command = match (question, &view.status) {
        (Some(q), Status::Idle) => Command::Ask { text: q.into() },
        (None, Status::Held(turn)) => Command::Resume {
            turn: *turn,
            expected: view.revision,
        },
        (None, Status::Uncertain(_)) => {
            output.snapshot(&view)?;
            return Ok(3);
        }
        _ => return Err(Error::Conflict.into()),
    };
    let mut events = handle.subscribe(Some(view.cursor.clone()));
    let mut previews = handle.previews();
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    // Install the signal listener before emitting the session id.
    tokio::select! {biased; signal=&mut interrupt=>{signal?;return Ok(130)}, _=std::future::ready(())=>{}}
    output.opened()?;
    if question.is_none() {
        for event in &view.recent {
            if matches!(event.change, Change::Source { .. }) {
                output.event(event)?;
            }
        }
    }
    let id = view.revision.to_string().parse::<u128>()? + 1;
    let turn = handle
        .submit(CommandId(id), command)
        .await?
        .turn
        .ok_or(Error::Unconfirmed)?;
    let mut stopping = false;
    let mut drafts = true;
    let (code, cursor) = loop {
        tokio::select! {
            signal=&mut interrupt, if !stopping=>{
                signal?;
                stopping=true;
                match handle.submit(CommandId(id+1),Command::Stop{turn}).await{
                    Ok(_)|Err(Error::Conflict)=>{},
                    Err(e)=>return Err(e.into())
                }
            }
            event=events.next()=>{
                let first = event?.ok_or(Error::Unconfirmed)?;
                if let Some(terminal) = render_ready(&mut output, first, &mut events).await? {
                    break terminal;
                }
            }
            item=previews.next(),if drafts=>match item?{
                Some(preview)=>output.preview(&preview)?,
                None=>drafts=false
            }
        }
    };
    render_status(&mut output, cursor, &mut events, handle.snapshot().await?).await?;
    Ok(code)
}

async fn render_status(
    output: &mut Renderer<impl std::io::Write>,
    mut cursor: Cursor,
    events: &mut impl Feed<Committed>,
    mut status: Snapshot,
) -> Result<()> {
    // A queued follow-up can be promoted in the same revision as the answer.
    // Drain through this snapshot only, comparing exclusive positions.
    while cursor != status.cursor {
        let event = events.next().await?.ok_or(Error::Unconfirmed)?;
        output.event(&event)?;
        cursor = event.cursor;
    }
    status.recent.clear();
    output.snapshot(&status)?;
    Ok(())
}

// Share one sink acknowledgment across at most four committed records.
// Never wait for a sibling or read past a terminal change.
async fn render_ready(
    output: &mut Renderer<impl std::io::Write>,
    mut event: Committed,
    events: &mut impl Feed<Committed>,
) -> Result<Option<(u8, Cursor)>> {
    // Acceptance is the caller's start time for first useful output.
    if matches!(event.change, Change::Accepted(_)) {
        output.event(&event)?;
        return Ok(None);
    }
    for count in 1..=4 {
        output.queue_event(&event)?;
        let code = match event.change {
            Change::Answer { .. } => Some(0),
            Change::Failed { .. } => Some(1),
            Change::Stopped => Some(130),
            Change::ReconciliationRequired => Some(3),
            _ => None,
        };
        if code.is_some() || count == 4 {
            output.flush()?;
            return Ok(code.map(|code| (code, event.cursor)));
        }
        tokio::select! {
            biased;
            next = events.next() => match next {
                Ok(Some(next)) => event = next,
                other => {
                    output.flush()?;
                    return Err(other.err().unwrap_or(Error::Unconfirmed).into());
                }
            },
            _ = std::future::ready(()) => break,
        }
    }
    output.flush()?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};

    #[derive(Default)]
    struct Output(Vec<u8>, usize);
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.1 += 1;
            Ok(())
        }
    }

    struct Ready(std::vec::IntoIter<Committed>);
    impl Feed<Committed> for Ready {
        async fn next(&mut self) -> std::result::Result<Option<Committed>, Error> {
            match self.0.next() {
                Some(event) => Ok(Some(event)),
                None => std::future::pending().await,
            }
        }
    }

    fn event(id: u128) -> Committed {
        Committed {
            turn: Some("2".parse().unwrap()),
            revision: id.to_string().parse().unwrap(),
            cursor: serde_json::from_value(serde_json::json!(format!("c{id}"))).unwrap(),
            change: if id == 6 {
                Change::Stopped
            } else {
                Change::Resumed(CommandId(id))
            },
        }
    }

    #[tokio::test]
    async fn flushes_at_limit_terminal_and_pending_feed() {
        let mut sink = Output::default();
        let mut renderer = Renderer::new(&mut sink, true, "1".parse().unwrap());
        let mut feed = Ready((1..=7).map(event).collect::<Vec<_>>().into_iter());
        for expected in [None, Some(130), None] {
            let first = feed.0.next().unwrap();
            let result = tokio::select! {
                biased;
                result = render_ready(&mut renderer, first, &mut feed) => result.unwrap(),
                _ = std::future::ready(()) => panic!("waited for another event"),
            };
            assert_eq!(result, expected.map(|code| (code, event(6).cursor)));
        }
        assert_eq!(sink.1, 3);
        let cursors: Vec<_> = String::from_utf8(sink.0)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["cursor"].clone())
            .collect();
        assert_eq!(cursors, ["c1", "c2", "c3", "c4", "c5", "c6", "c7"]);
    }

    #[tokio::test]
    async fn status_includes_same_revision_promotion_and_stops_at_snapshot() {
        let mut sink = Vec::new();
        let mut renderer = Renderer::new(&mut sink, true, "1".parse().unwrap());
        let mut promoted = event(7);
        promoted.change = Change::Promoted(CommandId(7));
        promoted.revision = event(6).revision;
        let status = Snapshot {
            cursor: promoted.cursor.clone(),
            revision: promoted.revision,
            status: Status::Running(promoted.turn.unwrap()),
            recent: vec![event(6), promoted.clone()],
        };
        let mut feed = Ready(vec![promoted, event(8)].into_iter());
        render_status(&mut renderer, event(6).cursor, &mut feed, status)
            .await
            .unwrap();
        assert_eq!(feed.0.len(), 1);
        let rows: Vec<serde_json::Value> = String::from_utf8(sink)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["kind"], "promoted");
        assert_eq!(rows[1]["kind"], "status");
        assert!(rows.iter().all(|row| row["cursor"] == "c7"));
    }
}
