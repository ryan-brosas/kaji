//! The CLI owns process resources. Only the session owner may advance a turn.
mod output;
mod scripted;

use crate::render::Renderer;
use kaji_runtime::session::*;
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const OPENING: &str = "Where does this CLI reject extra arguments, and which test covers it?";
const USAGE:&str="Usage: kaji ask --state-dir DIR --profile scripted|deepseek [--mode direct|guest] [--json] QUESTION
       kaji session show ID --state-dir DIR [--json]
       kaji resume ID --state-dir DIR --profile scripted|deepseek [--mode direct|guest] [--json]
Use a separate private state directory per session, outside the checkout.
Scripted asks support --pause-after-tool. Resume other recordings with --case QUESTION.
DeepSeek requires an approved KAJI_DEEPSEEK_PROFILE and KAJI_DEEPSEEK_API_KEY.";

struct Args<'a> {
    state: PathBuf,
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
    let id = match command {
        "ask" => None,
        "session" if words.next()?? == "show" => Some(words.next()??.parse().ok()?),
        "resume" => Some(words.next()??.parse().ok()?),
        _ => return None,
    };
    let (mut state, mut profile, mut case, mut mode, mut question) = (None, None, None, None, None);
    let (mut json, mut pause) = (false, false);
    while let Some(word) = words.next() {
        match word? {
            "--state-dir" if state.is_none() => state = Some(PathBuf::from(words.next()??)),
            "--json" if !json => json = true,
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
    if command != "session" && !matches!(profile, Some("scripted" | "deepseek")) {
        return None;
    }
    if (case.is_some() || pause) && profile != Some("scripted") {
        return None;
    }
    let guest = match mode.unwrap_or("direct") {
        "direct" => false,
        "guest" => true,
        _ => return None,
    };
    let state = std::path::absolute(state?).ok()?;
    Some(Args {
        state,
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

async fn execute(args: Args<'_>) -> Result<u8> {
    if let Some(id) = args.id {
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
    let profile = match args.profile {
        Some("scripted") => {
            scripted::recording(args.question.or(args.case).unwrap_or(OPENING), args.guest)
                .ok_or("unsupported scripted question")?
        }
        Some("deepseek") => {
            let raw = env::var("KAJI_DEEPSEEK_PROFILE").map_err(|_| "missing DeepSeek profile")?;
            let options: DeepSeekOptions =
                serde_json::from_str(&raw).map_err(|_| "invalid DeepSeek profile")?;
            if options.guest != args.guest {
                return Err("mode differs from approved profile".into());
            }
            ModelProfile::DeepSeek(options)
        }
        _ => return Err(Error::Denied.into()),
    };
    let session = Session::open(OpenOptions {
        root: env::current_dir()?,
        allow_directories: false,
        state_dir: args.state,
        allowed: vec!["src/main.rs".into(), "tests/cli.rs".into()],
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
    let code = loop {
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
                let event=event?.ok_or(Error::Unconfirmed)?;
                output.event(&event)?;
                match event.change{
                    Change::Answer{..}=>break 0,
                    Change::Failed{..}=>break 1,
                    Change::Stopped=>break 130,
                    Change::ReconciliationRequired=>break 3,
                    _=>{}
                }
            }
            item=previews.next(),if drafts=>match item?{
                Some(preview)=>output.preview(&preview)?,
                None=>drafts=false
            }
        }
    };
    let mut status = handle.snapshot().await?;
    status.recent.clear();
    output.snapshot(&status)?;
    Ok(code)
}
