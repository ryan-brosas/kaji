//! A stopped reader must not pin the owner or its directory lease forever.
//! Send one bounded batch at a time. A timed-out sink ends this CLI invocation.
use std::io::{self, Write};
#[cfg(unix)]
use std::sync::mpsc;

#[cfg(unix)]
struct Sink {
    bytes: Vec<u8>,
    lines: mpsc::SyncSender<Vec<u8>>,
    results: mpsc::Receiver<io::Result<Vec<u8>>>,
}

#[cfg(unix)]
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.lines
            .try_send(std::mem::take(&mut self.bytes))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.bytes = self
            .results
            .recv_timeout(std::time::Duration::from_millis(500))
            .map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
            })??;
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn stdout() -> io::Result<impl Write> {
    use std::os::fd::AsFd;
    // Use an independent handle so process exit never waits for a stdout lock.
    let mut out = std::fs::File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let (lines, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let (tx, results) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("kaji-output".into())
        .spawn(move || {
            for mut line in rx {
                let result = out.write_all(&line).map(|()| {
                    line.clear();
                    line
                });
                if tx.send(result).is_err() {
                    break;
                }
            }
        })?;
    Ok(Sink {
        bytes: Vec::new(),
        lines,
        results,
    })
}

#[cfg(not(unix))]
pub(super) fn stdout() -> io::Result<impl Write> {
    Ok(io::stdout())
}

pub(super) fn explain(
    report: kaji_runtime::session::ToolExplanation,
    count: usize,
    default_files: bool,
    json: bool,
) -> io::Result<()> {
    let mut out = stdout()?;
    let (profile, origin) = match report.model {
        "recorded" => ("scripted", "built-in recording"),
        "deepseek" => ("deepseek", "KAJI_DEEPSEEK_PROFILE"),
        "zro" => ("zro", "KAJI_ZRO_PROFILE"),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let mode = if report.guest { "guest" } else { "direct" };
    let tool = report.tool;
    let owner = if tool == "fabric_exec" {
        "guest"
    } else {
        "workspace"
    };
    let grants = if default_files { "defaults" } else { "--file" };
    let (exposure, reason) = match report.model_tool {
        None => ("disabled", "Direct mode excludes guest programs."),
        Some(name) if name == tool => ("declared", "The initial request declares this tool."),
        Some(_) => (
            "guest",
            "Only a checked guest program can call this operation.",
        ),
    };
    if json {
        let row = serde_json::json!({
            "v":1, "kind":"tool_explanation", "profile":profile, "origin":origin, "mode":mode,
            "workspace":"repository", "scope":"exact_files", "grant_count":count,
            "grant_source":grants, "tool":tool, "owner":owner, "exposure":exposure,
            "model_tool":report.model_tool, "reason":reason,
        });
        writeln!(out, "{row}")?;
    } else {
        writeln!(out, "{tool} ({owner}). {reason}")?;
        writeln!(
            out,
            "Profile {profile} ({origin}), mode {mode}. Model tool {}.",
            report.model_tool.unwrap_or("none")
        )?;
        writeln!(
            out,
            "Repository scope. Exact file grants from {grants} ({count})."
        )?;
    }
    out.flush()
}
