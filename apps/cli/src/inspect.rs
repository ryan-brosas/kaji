//! The CLI owns process resources. Only the session owner may advance a turn.
#[cfg(all(feature = "daemon", target_os = "linux"))]
pub(crate) mod daemon;
mod output;
mod scripted;
#[cfg(all(feature = "terminal", target_os = "linux"))]
mod terminal;

use crate::render::Renderer;
use kaji_runtime::session::*;
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const OPENING: &str = "Where does this CLI reject extra arguments, and which test covers it?";
const USAGE:&str="Usage: kaji ask --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json] QUESTION
       kaji session show ID --state-dir DIR [--json]
       kaji session receipt ID --command COMMAND_ID --state-dir DIR [--json]
       kaji session stdio ID --state-dir DIR
       kaji session verify ID --state-dir DIR [--json]
       kaji session backup ID --state-dir DIR --to NEW_PRIVATE_DIR --json
       kaji session verify-backup ID --state-dir BACKUP_DIR --json
       kaji session compare-backup ID --state-dir DIR --backup BACKUP_DIR --json
       kaji session trace ID --state-dir DIR [--after CURSOR] [--through CURSOR] --json
       kaji session deliveries ID --state-dir DIR --json < cursors.json
       kaji session usage ID --state-dir DIR [--json]
       kaji session record-usage ID --state-dir DIR --request COMMAND_ID --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json] < reviewed.json
       kaji session outstanding ID --state-dir DIR [--json]
       kaji session review-replacement ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json]
       kaji session queue ID --state-dir DIR [--json]
       kaji session withdraw ID --command QUEUED_ID --request NEW_ID --expected REVISION --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json]
       kaji session branch ID --from ANSWER_CURSOR --expected REVISION --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--json] QUESTION
       kaji session history ID --state-dir DIR [--after CURSOR] [--compact] [--json [--response-digests]]
       kaji session backup-history ID --state-dir BACKUP_DIR [--after CURSOR] [--compact] [--json [--response-digests]]
       kaji session context ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--at ANSWER_CURSOR] [--max-bytes N] [--expand [--exchange N]] [--json]
       kaji session context ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--at ANSWER_CURSOR] [--max-bytes N] --for responses|messages --json
       kaji session recall ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--at ANSWER_CURSOR] --query TEXT [--terms] [--after LINK | --follow LINK [--offset N] [--max-bytes N]] --json
       kaji resume ID --state-dir DIR --profile scripted|deepseek|zro [--mode direct|guest] [--file RELATIVE ...] [--replace-uncertain ATTEMPT --expected REVISION] [--json]
Replacing an uncertain request can incur a second charge. Check the original with the provider first.
Resume accepts --command COMMAND_ID to require the latest execution command.
Context --expand reads a private context JSON report from stdin.
Add --exchange N --json to read one omitted call group, starting at 1.
Context --for requires --json and previews a provider request without sending it.
It cannot be combined with --expand or --exchange. Context defaults to 6912 bytes.
Repeat --file to replace the default src/main.rs and tests/cli.rs grants.
Use a separate private state directory per session, outside the checkout.
Scripted and Zro asks support --pause-after-tool. Resume other recordings with --case QUESTION.
DeepSeek requires an approved KAJI_DEEPSEEK_PROFILE and KAJI_DEEPSEEK_API_KEY.
Zro requires an approved KAJI_ZRO_PROFILE and KAJI_ZRO_API_KEY.";

const DOCTOR: &str = "Usage: kaji doctor --explain find|grep|read|fabric_exec
       [--profile scripted|deepseek|zro] [--mode direct|guest] [--file RELATIVE ...] [--json]

Check the initial tool list without starting a session. Defaults to scripted direct mode.
Use pi.find, pi.grep or pi.read as aliases. Repeat --file to replace the default grants.";

#[derive(Default)]
struct History {
    after: Option<Cursor>,
    through: Option<Cursor>,
    trace: bool,
    backup: bool,
    compact: bool,
    response_digests: bool,
}

#[derive(Default)]
struct Context {
    at: Option<Cursor>,
    limit: Option<usize>,
    request_format: Option<RequestFormat>,
    expand: bool,
    exchange: Option<usize>,
    recall: Option<(String, Recall)>,
    terms: bool,
    offset: Option<usize>,
}

enum Summary {
    Backup(PathBuf),
    VerifyBackup,
    CompareBackup(PathBuf),
    Usage,
    Outstanding,
    Queue,
    Verify,
    Deliveries,
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    Inspector,
    Receipt(CommandId),
    Stdio,
}

enum Destination<'a> {
    State(PathBuf),
    Explain { tool: &'a str, default_files: bool },
}

enum Question<'a> {
    Text(&'a str),
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    Compose,
}

struct Args<'a> {
    #[cfg(target_os = "linux")]
    disclosure: Option<(&'a str, &'a str)>,
    review_replacement: bool,
    record_usage: Option<CommandId>,
    resume_command: Option<CommandId>,
    replace_uncertain: Option<(u64, Revision)>,
    context: Option<Context>,
    branch: Option<(Cursor, Revision)>,
    summary: Option<Summary>,
    withdraw: Option<(CommandId, CommandId, Revision)>,
    history: Option<History>,
    destination: Destination<'a>,
    files: Vec<String>,
    id: Option<SessionId>,
    question: Option<Question<'a>>,
    profile: Option<&'a str>,
    case: Option<&'a str>,
    guest: bool,
    json: bool,
    pause: bool,
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    guide: Option<terminal::Guide<'a>>,
}

fn parse(args: &[OsString]) -> Option<Args<'_>> {
    let mut words = args.iter().map(|s| s.to_str());
    let command = words.next()??;
    let mut explain = None;
    let mut receipt = false;
    let mut branch = false;
    let mut summary = None;
    let mut backup = false;
    let mut compare_backup = false;
    let mut withdraw = false;
    let mut record_usage = false;
    let mut review_replacement = false;
    let (mut command_id, mut request) = (None, None);
    let (mut from, mut expected) = (None, None);
    let mut replace = None;
    let mut history = None;
    let mut context = None;
    let mut recall = false;
    let (mut query, mut after, mut follow) = (None, None, None);
    let id = match command {
        "ask" | "doctor" => None,
        "session" => {
            match words.next()?? {
                "branch" => branch = true,
                "receipt" => receipt = true,
                "stdio" => summary = Some(Summary::Stdio),
                "queue" => summary = Some(Summary::Queue),
                "usage" => summary = Some(Summary::Usage),
                "record-usage" => record_usage = true,
                "outstanding" => summary = Some(Summary::Outstanding),
                "review-replacement" => review_replacement = true,
                "verify" => summary = Some(Summary::Verify),
                "deliveries" => summary = Some(Summary::Deliveries),
                #[cfg(all(feature = "terminal", target_os = "linux"))]
                "inspector" => summary = Some(Summary::Inspector),
                "backup" => backup = true,
                "compare-backup" => compare_backup = true,
                "verify-backup" => summary = Some(Summary::VerifyBackup),
                "withdraw" => withdraw = true,
                "trace" => {
                    history = Some(History {
                        trace: true,
                        ..History::default()
                    })
                }
                "history" => history = Some(History::default()),
                "backup-history" => {
                    history = Some(History {
                        backup: true,
                        ..History::default()
                    })
                }
                "context" => context = Some(Context::default()),
                "recall" => {
                    recall = true;
                    context = Some(Context::default());
                }
                "show" => {}
                _ => return None,
            }
            Some(words.next()??.parse().ok()?)
        }
        "resume" => Some(words.next()??.parse().ok()?),
        _ => return None,
    };
    let profiled = command != "session"
        || context.is_some()
        || branch
        || withdraw
        || record_usage
        || review_replacement;
    #[cfg(target_os = "linux")]
    let mut disclosure = None;
    let (mut state, mut profile, mut case, mut mode, mut question) = (None, None, None, None, None);
    let mut files = Vec::new();
    let (mut json, mut pause) = (false, false);
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    let mut guide = false;
    while let Some(word) = words.next() {
        match word? {
            "--explain" if command == "doctor" && explain.is_none() => {
                let name = words.next()??;
                let action = name.strip_prefix("pi.").unwrap_or(name);
                if name != "fabric_exec" && !kaji_runtime::actions::CATALOG.contains(&action) {
                    return None;
                }
                explain = Some(action);
            }
            "--state-dir" if command != "doctor" && state.is_none() => {
                state = Some(PathBuf::from(words.next()??))
            }
            "--to" if backup && summary.is_none() => {
                summary = Some(Summary::Backup(std::path::absolute(words.next()??).ok()?))
            }
            "--backup" if compare_backup && summary.is_none() => {
                summary = Some(Summary::CompareBackup(
                    std::path::absolute(words.next()??).ok()?,
                ))
            }
            #[cfg(target_os = "linux")]
            "--disclose-catalog" if profiled && command != "doctor" && disclosure.is_none() => {
                disclosure = Some((words.next()??, words.next()??));
            }
            "--file" if profiled && files.len() < 32 => files.push(words.next()??.to_owned()),
            "--json" if !json => json = true,
            "--from" if branch && from.is_none() => from = Some(words.next()??.parse().ok()?),
            "--command" if (withdraw || receipt || command == "resume") && command_id.is_none() => {
                command_id = Some(words.next()??.parse().ok()?)
            }
            "--request" if (withdraw || record_usage) && request.is_none() => {
                request = Some(words.next()??.parse().ok()?)
            }
            "--replace-uncertain" if command == "resume" && replace.is_none() => {
                replace = Some(words.next()??.parse().ok()?)
            }
            "--expected" if (branch || withdraw || command == "resume") && expected.is_none() => {
                expected = Some(words.next()??.parse().ok()?)
            }
            "--query" if recall && query.is_none() => query = Some(words.next()??.to_owned()),
            "--terms" if recall && !context.as_ref()?.terms => context.as_mut()?.terms = true,
            "--follow" if recall && follow.is_none() => follow = Some(words.next()??.to_owned()),
            "--offset" if recall && context.as_ref()?.offset.is_none() => {
                context.as_mut()?.offset = Some(words.next()??.parse().ok()?);
            }
            "--after" if recall && after.is_none() => after = Some(words.next()??.to_owned()),
            "--at" if context.as_ref()?.at.is_none() => {
                context.as_mut()?.at = Some(words.next()??.parse().ok()?);
            }
            "--max-bytes" if context.as_ref()?.limit.is_none() => {
                let limit = words.next()??.parse().ok()?;
                if !(1..=262144).contains(&limit) {
                    return None;
                }
                context.as_mut()?.limit = Some(limit);
            }
            "--for" if !recall && context.as_ref()?.request_format.is_none() => {
                context.as_mut()?.request_format = Some(match words.next()?? {
                    "responses" => RequestFormat::Responses,
                    "messages" => RequestFormat::Messages,
                    _ => return None,
                });
            }
            "--expand" if !recall && !context.as_ref()?.expand => context.as_mut()?.expand = true,
            "--exchange" if !recall && context.as_ref()?.exchange.is_none() => {
                context.as_mut()?.exchange = Some(words.next()??.parse().ok()?);
            }
            "--after" if history.as_ref()?.after.is_none() => {
                history.as_mut()?.after = Some(words.next()??.parse().ok()?);
            }
            "--through" if history.as_ref()?.trace && history.as_ref()?.through.is_none() => {
                history.as_mut()?.through = Some(words.next()??.parse().ok()?);
            }
            "--response-digests"
                if !history.as_ref()?.trace && !history.as_ref()?.response_digests =>
            {
                history.as_mut()?.response_digests = true
            }
            "--compact" if !history.as_ref()?.trace && !history.as_ref()?.compact => {
                history.as_mut()?.compact = true
            }
            "--profile" if profile.is_none() && profiled => profile = Some(words.next()??),
            "--mode" if mode.is_none() && profiled => mode = Some(words.next()??),
            "--pause-after-tool" if !pause && command == "ask" => pause = true,
            #[cfg(all(feature = "terminal", target_os = "linux"))]
            "--guide" if !guide && command == "ask" => guide = true,
            #[cfg(all(feature = "terminal", target_os = "linux"))]
            "--compose" if command == "ask" && question.is_none() => {
                question = Some(Question::Compose)
            }
            "--case"
                if case.is_none()
                    && (command == "resume"
                        || context.is_some()
                        || withdraw
                        || record_usage
                        || review_replacement) =>
            {
                case = Some(words.next()??)
            }
            q if !q.starts_with('-')
                && (command == "ask" || branch)
                && question.is_none()
                && !q.trim().is_empty() =>
            {
                question = Some(Question::Text(q))
            }
            _ => return None,
        }
    }
    if let Some(ctx) = &context
        && ctx.exchange.is_some()
        && (!json || !ctx.expand || ctx.exchange == Some(0))
    {
        return None;
    }
    if let Some(ctx) = &context
        && ctx.request_format.is_some()
        && (!json || ctx.expand || ctx.exchange.is_some())
    {
        return None;
    }
    if recall {
        let ctx = context.as_mut()?;
        let action = match (after, follow, ctx.limit) {
            (after, None, None) if json && ctx.offset.is_none() => Recall::Search { after },
            (None, Some(link), limit) if json && limit.unwrap_or(8192) <= 8192 => Recall::Follow {
                link,
                max_bytes: limit.unwrap_or(8192),
            },
            _ => return None,
        };
        ctx.recall = Some((query?, action));
    }
    if (command == "ask" || branch) && question.is_none() {
        return None;
    }
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    if json && (guide || matches!(question, Some(Question::Compose))) {
        return None;
    }
    if history
        .as_ref()
        .is_some_and(|h| h.trace || h.response_digests)
        && !json
    {
        return None;
    }
    let destination = if command == "doctor" {
        profile.get_or_insert("scripted");
        Destination::Explain {
            tool: explain?,
            default_files: files.is_empty(),
        }
    } else {
        Destination::State(std::path::absolute(state?).ok()?)
    };
    if profiled && !matches!(profile, Some("scripted" | "deepseek" | "zro")) {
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
    #[cfg(target_os = "linux")]
    if disclosure.is_some() && !guest {
        return None;
    }
    if (json && matches!(summary, Some(Summary::Stdio)))
        || ((backup || compare_backup) && (summary.is_none() || !json))
        || (!json && matches!(summary, Some(Summary::VerifyBackup | Summary::Deliveries)))
    {
        return None;
    }
    if files.is_empty() {
        files = vec!["src/main.rs".into(), "tests/cli.rs".into()];
    } else {
        kaji_runtime::program::validate_files(&files).ok()?;
    }
    if receipt {
        summary = Some(Summary::Receipt(command_id?));
    }
    if command == "resume" && replace.is_some() != expected.is_some() {
        return None;
    }
    Some(Args {
        #[cfg(target_os = "linux")]
        disclosure,
        review_replacement,
        record_usage: if record_usage { Some(request?) } else { None },
        replace_uncertain: replace.zip(expected),
        resume_command: if command == "resume" {
            command_id
        } else {
            None
        },
        summary,
        withdraw: if withdraw {
            Some((command_id?, request?, expected?))
        } else {
            None
        },
        branch: if branch {
            Some((from?, expected?))
        } else {
            None
        },
        context,
        history,
        destination,
        files,
        id,
        question,
        profile,
        case,
        guest,
        json,
        pause,
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        guide: if guide {
            Some(terminal::Guide {
                profile: profile?,
                guest,
            })
        } else {
            None
        },
    })
}

pub fn run(words: &[OsString]) -> ExitCode {
    let usage = if words.first().is_some_and(|cmd| cmd == "doctor") {
        DOCTOR
    } else {
        USAGE
    };
    if words.len() == 2 && words[1] == "--help" {
        println!("{usage}");
        #[cfg(target_os = "linux")]
        if words[0] != "doctor" {
            println!(
                "\nWith --profile and --mode guest, --disclose-catalog /private/list.json DIGEST\n\
                 lets the model see reviewed tool names, field names and digests. Use the\n\
                 same saved import list and catalog digest to reopen the session."
            );
        }
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        if words[0] == "ask" {
            println!(
                "\nUse --compose in place of QUESTION to edit in a terminal.\nUse --guide to steer the running question. Both options require human output."
            );
        }
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        if words[0] == "session" {
            println!(
                "\nRead-only panel\n  kaji session inspector ID --state-dir DIR [--json] < cursors.json"
            );
        }
        return ExitCode::SUCCESS;
    }
    let Some(args) = parse(words) else {
        eprintln!("{usage}");
        return 2.into();
    };
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    let guiding = args.guide.is_some();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| rt.block_on(execute(args)));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            // A stalled terminal may also own stderr. Writing a diagnostic
            // back to it would turn the bounded screen timeout into a hang.
            #[cfg(all(feature = "terminal", target_os = "linux"))]
            if guiding
                && e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
                && std::io::IsTerminal::is_terminal(&std::io::stderr())
            {
                return ExitCode::FAILURE;
            }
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

fn read_report(limit: u64, redirect: &'static str) -> Result<Vec<u8>> {
    use std::io::{self, IsTerminal, Read};
    let input = io::stdin();
    if input.is_terminal() {
        return Err(redirect.into());
    }
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("oversized report".into());
    }
    Ok(bytes)
}

fn observations() -> Result<Vec<Cursor>> {
    let bytes = read_report(32 * 1024, "redirect an array of event cursors into stdin")?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid cursor list".into())
}

#[cfg(all(any(feature = "terminal", feature = "hub"), target_os = "linux"))]
pub(crate) async fn inspector(state: PathBuf, id: SessionId) -> Result<InspectorGrant> {
    let mut package = InspectorPackage::default();
    package
        .install(state, id, observations()?, |_| Ok(()))
        .await?;
    Ok(package.grant()?)
}

fn read_usage() -> Result<ReviewedUsage> {
    let bytes = read_report(4096, "redirect a reviewed usage report into record-usage")?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid usage report".into())
}

fn read_fold() -> Result<ContextFold> {
    // Allow for terminal-safe escaping and the JSON envelope around the
    // 256 KiB projection. Only the opaque link is submitted for validation.
    let bytes = read_report(1024 * 1024, "redirect a context JSON report into --expand")?;
    let report: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid context report")?;
    if report["v"] != 1 || report["kind"] != "context" {
        return Err("expected a context report".into());
    }
    let link = report["payload"]["fold"]["link"]
        .as_str()
        .ok_or("no context fold")?;
    serde_json::from_str(link).map_err(|_| "invalid context fold".into())
}

fn select_profile(profile: Option<&str>, guest: bool, case: &str) -> Result<ModelProfile> {
    Ok(match profile {
        Some("scripted") => {
            scripted::recording(case, guest).ok_or("unsupported scripted question")?
        }
        Some("deepseek") => ModelProfile::DeepSeek(live_options("KAJI_DEEPSEEK_PROFILE", guest)?),
        Some("zro") => ModelProfile::Zro(live_options("KAJI_ZRO_PROFILE", guest)?),
        _ => return Err(Error::Denied.into()),
    })
}

async fn execute(args: Args<'_>) -> Result<u8> {
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    if args.guide.is_some() && !terminal::interactive() {
        return Err("guide needs an interactive terminal".into());
    }
    let state = match args.destination {
        Destination::State(dir) => dir,
        Destination::Explain {
            tool,
            default_files,
        } => {
            let profile = select_profile(args.profile, args.guest, OPENING)?;
            let count = args.files.len();
            let report =
                Session::explain_tool(env::current_dir()?, args.files, profile, tool).await?;
            output::explain(report, count, default_files, args.json)?;
            return Ok(0);
        }
    };
    let mut previous = None;
    if let Some(id) = args.id
        && args.context.is_none()
        && !args.review_replacement
        && args.record_usage.is_none()
    {
        if let Some(summary) = args.summary {
            let mut out = output::stdout()?;
            let mut renderer = Renderer::new(&mut out, args.json, id);
            match summary {
                Summary::Stdio => {
                    use kaji_runtime::protocol::{Connection, read_frame};
                    let connection = Connection::open(state, id).await?;
                    let mut input = std::io::stdin().lock();
                    while let Some(frame) = read_frame(&mut input)? {
                        connection.respond(frame, &mut out).await?;
                    }
                }
                Summary::Backup(to) => renderer.backup(&Session::backup(state, id, to).await?)?,
                Summary::VerifyBackup => {
                    renderer.backup(&Session::verify_backup(state, id).await?)?
                }
                Summary::CompareBackup(dir) => {
                    renderer.backup_comparison(&Session::compare_backup(dir, id, state).await?)?
                }
                Summary::Usage => renderer.usage(&Session::usage(state, id).await?)?,
                Summary::Outstanding => {
                    renderer.outstanding(&Session::outstanding(state, id).await?)?
                }
                Summary::Queue => renderer.queue(&Session::pending_inputs(state, id).await?)?,
                Summary::Verify => renderer.verified(&Session::verify(state, id).await?)?,
                Summary::Deliveries => {
                    renderer.deliveries(&Session::deliveries(state, id, observations()?).await?)?;
                }
                #[cfg(all(feature = "terminal", target_os = "linux"))]
                Summary::Inspector => {
                    let grant = inspector(state, id).await?;
                    if !args.json {
                        terminal::show(&grant).await?;
                    }
                    renderer.inspector(grant.report()?)?;
                }
                Summary::Receipt(command) => {
                    let receipt = Session::receipt(state, id, command).await?;
                    renderer.receipt(command, receipt.as_ref())?;
                }
            }
            return Ok(0);
        }
        if let Some(history) = args.history {
            if history.trace {
                use std::io::Write;
                // Bypass the normal renderer, which includes the session ID.
                let mut bytes =
                    Session::trace_json(state, id, history.after, history.through).await?;
                bytes.push(b'\n');
                let mut out = output::stdout()?;
                out.write_all(&bytes)?;
                out.flush()?;
                return Ok(0);
            }
            let page = if history.backup {
                Session::backup_history(state, id, history.after).await?
            } else {
                Session::history(state, id, history.after).await?
            };
            Renderer::new(output::stdout()?, args.json, id).history(
                &page,
                history.compact,
                history.response_digests,
            )?;
            return Ok(0);
        }
        let (view, receipt) =
            if args.profile.is_some() && args.branch.is_none() && args.withdraw.is_none() {
                Session::reconnect(state.clone(), id).await?
            } else {
                (Session::inspect(state.clone(), id).await?, None)
            };
        if let Some((_, expected)) = &args.branch {
            if view.revision != *expected || !matches!(view.status, Status::Finished(_)) {
                return Err(Error::Conflict.into());
            }
        } else if args.withdraw.is_some() {
            if !matches!(view.status, Status::Held(_) | Status::Uncertain(_)) {
                return Err(Error::Conflict.into());
            }
        } else if args.profile.is_none() || matches!(view.status, Status::Idle) {
            Renderer::new(output::stdout()?, args.json, id).snapshot(&view)?;
            return Ok(if args.profile.is_some() { 3 } else { 0 });
        } else {
            let receipt = receipt.ok_or(Error::Unconfirmed)?;
            if args.resume_command.is_some_and(|id| id != receipt.command) {
                return Err(Error::Conflict.into());
            }
            if let Some((_, expected)) = args.replace_uncertain {
                if !matches!(view.status, Status::Uncertain(_)) || expected != view.revision {
                    return Err(Error::Conflict.into());
                }
            } else if matches!(view.status, Status::Finished(_) | Status::Uncertain(_)) {
                Renderer::new(output::stdout()?, args.json, id).snapshot(&view)?;
                return Ok(if matches!(view.status, Status::Uncertain(_)) {
                    3
                } else {
                    0
                });
            }
            previous = Some((view, receipt));
        }
    }
    // Keep one listener through composition, opening and the accepted turn.
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    let draft;
    let question = match args.question {
        Some(Question::Text(text)) => Some(text),
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        Some(Question::Compose) => {
            let profile = args.profile.ok_or(Error::Denied)?;
            let submitted = tokio::select! {
                biased;
                signal = &mut interrupt => { signal?; return Ok(130); }
                text = terminal::compose(profile, args.guest) => text?,
            };
            let Some(text) = submitted else {
                return Ok(0);
            };
            draft = text;
            Some(draft.as_str())
        }
        None => None,
    };
    let profile = select_profile(
        args.profile,
        args.guest,
        question.or(args.case).unwrap_or(OPENING),
    )?;
    let options = OpenOptions {
        root: env::current_dir()?,
        allow_directories: false,
        state_dir: state,
        allowed: args.files,
        target: args.id.map_or(Target::New, Target::Existing),
        profile,
        pause_after_tool: args.pause,
    };
    #[cfg(target_os = "linux")]
    let options = match args.disclosure {
        Some((path, digest)) => {
            let catalog = crate::import::saved_catalog(std::path::Path::new(path), digest)
                .ok_or("invalid private import listing or catalog digest")?;
            options.with_catalog(&catalog, digest)?
        }
        None => SessionOptions::from(options),
    };
    if args.review_replacement {
        let review = Session::review_replacement(options).await?;
        Renderer::new(output::stdout()?, args.json, args.id.ok_or(Error::Denied)?)
            .replacement(&review)?;
        return Ok(0);
    }
    if let Some(context) = args.context {
        let id = args.id.ok_or(Error::Denied)?;
        if let Some((query, action)) = context.recall {
            let query = if context.terms {
                RecallQuery::Terms(&query)
            } else {
                RecallQuery::Literal(&query)
            };
            let (page, continuation) = match (action, context.offset) {
                (Recall::Follow { link, max_bytes }, Some(offset)) => {
                    let (page, next) = Session::recall_slice_matching(
                        options, context.at, query, &link, offset, max_bytes,
                    )
                    .await?;
                    (page, Some(next))
                }
                (action, None) => (
                    Session::recall_matching(options, context.at, query, action).await?,
                    None,
                ),
                _ => return Err(Error::Denied.into()),
            };
            Renderer::new(output::stdout()?, true, id).recall(page, continuation)?;
            return Ok(0);
        }
        let limit = context.limit.unwrap_or(6912);
        if let Some(format) = context.request_format {
            let bytes = Session::preview_request(options, context.at, format, limit).await?;
            Renderer::new(output::stdout()?, true, id).request_preview(format, &bytes)?;
            return Ok(0);
        }
        let expand = context.expand.then(read_fold).transpose()?;
        if let Some(index) = context.exchange {
            let fold = expand.ok_or(Error::Denied)?;
            let turn = fold.turn;
            let messages =
                Session::context_exchange(options, context.at, fold, index, limit).await?;
            Renderer::new(output::stdout()?, true, id).exchange(turn, index, &messages)?;
            return Ok(0);
        }
        let view = match context.at {
            Some(at) => Session::context_at(options, at, limit, expand).await?,
            None => Session::context(options, limit, expand).await?,
        };
        Renderer::new(output::stdout()?, args.json, id).context(view)?;
        return Ok(0);
    }
    let sink = output::stdout()?;
    if let Some(request) = args.record_usage {
        let id = args.id.ok_or(Error::Denied)?;
        let receipt = Session::record_usage(options, request, read_usage()?).await?;
        Renderer::new(sink, args.json, id).receipt(request, Some(&receipt))?;
        return Ok(0);
    }
    let session = Session::open(options).await?;
    let mut output = Renderer::new(sink, args.json, session.id());
    if let Some((command, request, expected)) = args.withdraw {
        let result = session
            .handle()
            .submit(request, Command::Withdraw { command, expected })
            .await;
        let queue = session.queued();
        session.shutdown().await?;
        result?;
        output.queue(&queue)?;
        return Ok(0);
    }
    let result = drive(
        &session,
        output,
        Start {
            question,
            branch: args.branch,
            previous,
            replacement: args.replace_uncertain,
            #[cfg(all(feature = "terminal", target_os = "linux"))]
            guide: args.guide,
        },
        interrupt,
    )
    .await;
    session.shutdown().await?;
    result
}

fn command_id() -> CommandId {
    use std::hash::{BuildHasher, RandomState};
    let seed = RandomState::new();
    let high = u128::from(seed.hash_one(0u8)) << 64;
    CommandId(high | u128::from(seed.hash_one(1u8)))
}

#[derive(Default)]
struct Start<'a> {
    question: Option<&'a str>,
    branch: Option<(Cursor, Revision)>,
    previous: Option<(Snapshot, Receipt)>,
    replacement: Option<(u64, Revision)>,
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    guide: Option<terminal::Guide<'a>>,
}

async fn drive(
    session: &Session,
    mut output: Renderer<impl std::io::Write>,
    start: Start<'_>,
    interrupt: impl Future<Output = std::io::Result<()>>,
) -> Result<u8> {
    let Start {
        question,
        branch,
        previous,
        replacement,
        ..
    } = start;
    let handle = session.handle();
    let view = handle.snapshot().await?;
    if let Some((before, receipt)) = previous
        && (handle.receipt(receipt.command).await?.as_ref() != Some(&receipt)
            || !same_execution(&before, &view))
    {
        return Err(Error::Conflict.into());
    }
    let command = match (question, &view.status, branch) {
        (Some(q), Status::Finished(_), Some((from, expected))) => Command::Branch {
            from,
            expected,
            text: q.into(),
        },
        (Some(q), Status::Idle, None) => Command::Ask { text: q.into() },
        (None, Status::Held(turn), None) => Command::Resume {
            turn: *turn,
            expected: view.revision,
        },
        (None, Status::Uncertain(turn), None) => {
            let Some((attempt, expected)) = replacement else {
                output.snapshot(&view)?;
                return Ok(3);
            };
            Command::ReplaceUncertain {
                turn: *turn,
                attempt,
                expected,
            }
        }
        _ => return Err(Error::Conflict.into()),
    };
    let mut events = handle.subscribe(Some(view.cursor.clone()));
    let mut previews = handle.previews();
    let mut interrupt: std::pin::Pin<Box<dyn Future<Output = std::io::Result<()>> + '_>> =
        Box::pin(interrupt);
    // Install the signal listener before emitting the session id.
    tokio::select! {biased; signal=&mut interrupt=>{signal?;return Ok(130)}, _=std::future::ready(())=>{}}
    // A lost opening or rejected command leaves the revision unchanged.
    // Use a fresh pair even then, and skip any IDs already used by the host.
    let (id, mut stop) = command_pair(&handle).await?;
    output.opened(id)?;
    if question.is_none() {
        for event in &view.recent {
            if matches!(event.change, Change::Source { .. }) {
                output.event(event)?;
            }
        }
    }
    let mut stopping = false;
    let mut stop_pending = false;
    let mut drafts = true;
    {
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        let guide = start
            .guide
            .map(|guide| output.screen().map(|s| (guide, s)))
            .transpose()?;
        let turn = handle
            .submit(id, command)
            .await?
            .turn
            .ok_or(Error::Unconfirmed)?;
        #[cfg(not(all(feature = "terminal", target_os = "linux")))]
        let _ = turn;
        #[cfg(all(feature = "terminal", target_os = "linux"))]
        if let Some((guide, screen)) = guide {
            // Replay committed output once the terminal is restored.
            drafts = false;
            let question = question.ok_or(Error::Denied)?;
            stop_pending = tokio::select! {
                signal = &mut interrupt => { signal?; true },
                stop = guide.run(screen, session, turn, view.cursor, stop, question) => stop?,
            };
        }
    }
    loop {
        if std::mem::take(&mut stop_pending) {
            stopping = true;
            // The guide and transcript can lag behind the current turn.
            if let Status::Running(turn) = handle.snapshot().await?.status {
                match handle.submit(stop, Command::Stop { turn }).await {
                    Ok(_) => {}
                    Err(Error::Conflict) => {
                        // Never redirect an already addressed stop.
                        stop = command_pair(&handle).await?.1;
                        interrupt = Box::pin(tokio::signal::ctrl_c());
                        stopping = false;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        tokio::select! {
            biased;
            signal=&mut interrupt, if !stopping=>{
                signal?;
                stop_pending=true;
            }
            event=events.next()=>{
                let first = event?.ok_or(Error::Unconfirmed)?;
                if let Some((code, terminal)) = render_ready(&mut output, first, &mut events).await? {
                    let status = handle.snapshot().await?;
                    if code != 0 || status.cursor == terminal.cursor {
                        render_status(&mut output, terminal.cursor, &mut events, status).await?;
                        return Ok(code);
                    }
                    // The owner can already be several turns ahead. Advance only
                    // through the promotion committed with this exact answer.
                    let (_,next) = promotion(&terminal, &mut events).await?;
                    output.event(&next)?;
                }
            }
            item=previews.next(),if drafts=>match item?{
                Some(preview)=>output.preview(&preview)?,
                None=>drafts=false
            }
        }
    }
}

async fn promotion(
    answer: &Committed,
    events: &mut impl Feed<Committed>,
) -> Result<(TurnId, Committed)> {
    let next = events.next().await?.ok_or(Error::Unconfirmed)?;
    if next.revision != answer.revision || !matches!(next.change, Change::Promoted(_)) {
        return Err(Error::Unconfirmed.into());
    }
    Ok((next.turn.ok_or(Error::Unconfirmed)?, next))
}

async fn command_pair(handle: &impl SessionHandle) -> Result<(CommandId, CommandId)> {
    loop {
        let id = command_id();
        let stop = CommandId(id.0 ^ 1);
        if handle.receipt(id).await?.is_none() && handle.receipt(stop).await?.is_none() {
            return Ok((id, stop));
        }
    }
}

// The only change allowed between read-only lookup and acquiring the
// writer is recovery of the interrupted turn itself.
fn same_execution(before: &Snapshot, current: &Snapshot) -> bool {
    if before.cursor == current.cursor {
        return true;
    }
    let Status::Running(turn) = before.status else {
        return false;
    };
    // The old owner may have recorded the response just before losing the
    // writer. Only report the resulting hold. Never use it to resume work.
    if let [.., prior, bound, last] = current.recent.as_slice()
        && let Change::ResponseBound { attempt, .. } = bound.change
        && prior.cursor == before.cursor
        && bound.turn == Some(turn)
        && last.turn == Some(turn)
        && last.change == Change::ReconciliationRequired
        && current.status == Status::Uncertain(turn)
    {
        return before
            .recent
            .iter()
            .rfind(|e| matches!(e.change, Change::Reserved(_)))
            .is_some_and(|e| e.turn == Some(turn) && e.change == Change::Reserved(attempt));
    }
    matches!(current.recent.as_slice(), [.., prior, last]
        if prior.cursor == before.cursor && last.turn == Some(turn)
        && matches!(last.change, Change::Stopped | Change::ReconciliationRequired))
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
) -> Result<Option<(u8, Committed)>> {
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
            return Ok(code.map(|code| (code, event)));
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

    #[cfg(target_os = "linux")]
    #[test]
    fn disclosure_requires_a_profiled_guest_command_and_one_pin() {
        let valid = |words: &str| {
            let args = words
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>();
            parse(&args).is_some()
        };
        let ask = "ask Q --state-dir state --profile scripted";
        let flag = "--disclose-catalog /private/list.json digest";
        assert!(valid(&format!("{ask} {flag} --mode guest")));
        assert!(!valid(&format!("{ask} {flag}")));
        assert!(!valid(&format!("{ask} --mode direct {flag}")));
        assert!(!valid(&format!("{ask} --mode guest {flag} {flag}")));
        assert!(!valid(&format!(
            "{ask} --mode guest --disclose-catalog /private/list.json"
        )));
        assert!(!valid(&format!(
            "doctor --explain fabric_exec --mode guest {flag}"
        )));
        assert!(!valid(&format!("session show 1 --state-dir state {flag}")));
    }

    #[test]
    fn response_digests_require_explicit_json_history() {
        let args = |command: &str, flags: &[&str]| {
            [
                "session",
                command,
                "1",
                "--state-dir",
                "state",
                "--response-digests",
            ]
            .into_iter()
            .chain(flags.iter().copied())
            .map(OsString::from)
            .collect::<Vec<_>>()
        };
        for command in ["history", "backup-history"] {
            let valid = args(command, &["--compact", "--json"]);
            assert!(parse(&valid).unwrap().history.unwrap().response_digests);
            assert!(parse(&args(command, &[])).is_none());
            assert!(parse(&args(command, &["--json", "--response-digests"])).is_none());
        }
        for command in ["trace", "show", "outstanding"] {
            assert!(parse(&args(command, &["--json"])).is_none());
        }
    }

    #[derive(Default)]
    struct Output {
        bytes: Vec<u8>,
        flushes: usize,
        fail_at: usize,
    }
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            if self.flushes == self.fail_at {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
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

    #[test]
    fn interrupt_targets_the_promoted_turn_before_its_answer_is_rendered() {
        use std::time::Duration;
        // The only blocking worker prepares both turns. Place a gate before
        // each preparation so the recorded model cannot win either race.
        fn gate() -> std::sync::mpsc::Sender<()> {
            let (release, wait) = std::sync::mpsc::channel();
            tokio::task::spawn_blocking(move || {
                let _ = wait.recv_timeout(Duration::from_secs(12));
            });
            release
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let temp = tempfile::tempdir().unwrap();
                let repo = temp.path().join("repo");
                std::fs::create_dir(&repo).unwrap();
                std::fs::write(repo.join("main.rs"), "exit(2);\n").unwrap();
                let answer = Response {
                    text: "done".into(),
                    calls: vec![],
                    usage: Some((10, 2)),
                    interrupted: false,
                };
                let session = Session::recorded(
                    repo,
                    vec!["main.rs".into()],
                    vec![answer],
                    Some(temp.path().join("state")),
                )
                .await
                .unwrap();
                let handle = session.handle();
                let mut events = handle.subscribe(None);
                let first = gate();
                let signal = async {
                    while !matches!(
                        events.next().await.unwrap().unwrap().change,
                        Change::Accepted(_)
                    ) {}
                    handle
                        .submit(
                            CommandId(75),
                            Command::FollowUp {
                                text: "next".into(),
                            },
                        )
                        .await
                        .unwrap();
                    let second = gate();
                    drop(first);
                    while !matches!(
                        events.next().await.unwrap().unwrap().change,
                        Change::Promoted(CommandId(75))
                    ) {}
                    // Only Stop can add another admission in this fixture.
                    tokio::spawn(async move {
                        while !matches!(
                            events.next().await.unwrap().unwrap().change,
                            Change::Accepted(_)
                        ) {}
                        drop(second);
                    });
                    Ok(())
                };
                let output = Renderer::new(Vec::new(), true, session.id());
                let code = tokio::time::timeout(
                    Duration::from_secs(10),
                    drive(
                        &session,
                        output,
                        Start {
                            question: Some("first"),
                            ..Start::default()
                        },
                        signal,
                    ),
                )
                .await
                .unwrap()
                .unwrap();
                let after = handle.snapshot().await.unwrap();
                session.shutdown().await.unwrap();
                assert_eq!(code, 130);
                let promoted = after
                    .recent
                    .iter()
                    .find(|e| e.change == Change::Promoted(CommandId(75)))
                    .unwrap();
                assert_eq!(after.status, Status::Held(promoted.turn.unwrap()));
                assert_eq!(after.recent.last().unwrap().change, Change::Stopped);
            });
    }

    #[tokio::test]
    async fn output_loss_before_and_after_admission_leaves_distinct_durable_receipts() {
        for flush in [1, 2] {
            let temp = tempfile::tempdir().unwrap();
            let state = temp.path().join("state");
            let session = Session::scripted_at(state.clone(), "answer".into())
                .await
                .unwrap();
            let id = session.id();
            let mut sink = Output {
                fail_at: flush,
                ..Output::default()
            };
            let output = Renderer::new(&mut sink, true, id);
            let error = drive(
                &session,
                output,
                Start {
                    question: Some("question"),
                    ..Start::default()
                },
                tokio::signal::ctrl_c(),
            )
            .await
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<io::Error>().unwrap().kind(),
                io::ErrorKind::BrokenPipe
            );
            session.shutdown().await.unwrap();
            let records: Vec<serde_json::Value> = sink
                .bytes
                .split(|&c| c == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect();
            assert_eq!(records.len(), flush);
            assert_eq!(records[0]["kind"], "opened");
            if flush == 2 {
                assert_eq!(records[1]["kind"], "accepted");
                assert_eq!(records[1]["payload"], records[0]["payload"]);
            }
            let command = records[0]["payload"]["command"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            let (view, receipt) = Session::reconnect(state.clone(), id).await.unwrap();
            assert_eq!(receipt, Session::receipt(state, id, command).await.unwrap());
            assert_eq!(receipt.is_some(), flush == 2);
            assert_eq!(view.status == Status::Idle, flush == 1);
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

    #[test]
    fn only_recovery_may_advance_a_reconnecting_head() {
        let turn = "2".parse().unwrap();
        let before = Snapshot {
            status: Status::Running(turn),
            revision: event(5).revision,
            cursor: event(5).cursor,
            recent: vec![event(5)],
        };
        let mut after = Snapshot {
            status: Status::Held(turn),
            revision: event(6).revision,
            cursor: event(6).cursor,
            recent: vec![event(5), event(6)],
        };
        assert!(same_execution(&before, &after));
        assert!(same_execution(&after, &after));
        after.recent.insert(1, event(7));
        assert!(!same_execution(&before, &after));
    }

    #[test]
    fn reconnect_can_report_an_intervening_response_binding_only_for_the_same_reservation() {
        let turn = "2".parse().unwrap();
        let mut reservation = event(4);
        reservation.change = Change::Reserved(3);
        let before = Snapshot {
            status: Status::Running(turn),
            revision: event(5).revision,
            cursor: event(5).cursor,
            recent: vec![reservation, event(5)],
        };
        let mut after = Snapshot {
            status: Status::Uncertain(turn),
            revision: event(7).revision,
            cursor: event(7).cursor,
            recent: vec![event(5), event(6), event(7)],
        };
        after.recent[1].change = Change::ResponseBound {
            attempt: 3,
            digest: [1; 32],
        };
        after.recent[2].change = Change::ReconciliationRequired;
        assert!(same_execution(&before, &after));
        after.recent[1].change = Change::ResponseBound {
            attempt: 2,
            digest: [1; 32],
        };
        assert!(!same_execution(&before, &after));
        after.recent[1].change = Change::ResponseBound {
            attempt: 3,
            digest: [1; 32],
        };
        after.status = Status::Held(turn);
        after.recent[2].change = Change::Stopped;
        assert!(!same_execution(&before, &after));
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
            assert_eq!(result, expected.map(|code| (code, event(6))));
        }
        assert_eq!(sink.flushes, 3);
        let cursors: Vec<_> = String::from_utf8(sink.bytes)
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
