//! One pinned SSH exchange. The adapter chooses a fixed helper and the
//! protocol. No command or executable comes from a profile.
use super::label;
use kaji_runtime::program;
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Review,
    #[cfg(feature = "fix")]
    Job,
    #[cfg(feature = "fix")]
    Team,
}

impl Helper {
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Review => "/usr/local/bin/kaji remote helper",
            #[cfg(feature = "fix")]
            Self::Job => "/usr/local/bin/kaji remote job-helper",
            // The forced command adds the operator-selected binding path.
            #[cfg(feature = "fix")]
            Self::Team => "/usr/local/bin/kaji team peer-helper",
        }
    }

    fn request_limit(self) -> usize {
        match self {
            Self::Review => 512,
            #[cfg(feature = "fix")]
            Self::Job => 512,
            #[cfg(feature = "fix")]
            Self::Team => 20 * 1024,
        }
    }

    pub(super) fn response_limit(self) -> usize {
        match self {
            Self::Review => 512 * 1024,
            #[cfg(feature = "fix")]
            Self::Team => 512 * 1024,
            // A 256 KiB patch or four 64 KiB streams, including JSON escaping.
            #[cfg(feature = "fix")]
            Self::Job => 2 * 1024 * 1024,
        }
    }

    pub(crate) fn write(self, value: &Value) -> Option<()> {
        let mut bytes = serde_json::to_vec(value).ok()?;
        bytes.push(b'\n');
        if bytes.len() > self.response_limit() {
            return None;
        }
        let mut out = io::stdout().lock();
        out.write_all(&bytes).ok()?;
        out.flush().ok()
    }

    /// One request per process. Bound input, dispatch and reply together.
    pub(crate) fn serve(self, handle: fn(&Value) -> Option<Value>) -> Option<()> {
        self.serve_raw(move |bytes| {
            let req = program::decode_object(bytes)?;
            let mut reply = handle(&req)?;
            reply.as_object_mut()?.insert("request".into(), req);
            Some(reply)
        })
    }

    pub(crate) fn serve_raw(
        self,
        handle: impl FnOnce(&[u8]) -> Option<Value> + Send + 'static,
    ) -> Option<()> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                let result = (|| {
                    let bytes = read(io::stdin().lock(), self.request_limit())?;
                    self.write(&handle(&bytes)?)
                })();
                let _ = tx.send(result);
            })
            .ok()?;
        rx.recv_timeout(DEADLINE).ok()?
    }
}

fn read(input: impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    input
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

pub(crate) struct Endpoint {
    profile: Value,
    pub(crate) port: u16,
    directory: PathBuf,
}

impl Endpoint {
    pub(crate) fn profile(&self) -> &Value {
        &self.profile
    }

    /// Require the common endpoint keys and exactly the adapter keys listed.
    pub(crate) fn load(path: &Path, fields: &[&str]) -> Option<Self> {
        // OpenSSH expands tokens in -o values. Only plain absolute paths to
        // fixed sibling files are permitted, even in an explicit local profile.
        let parent = path.parent()?;
        if !path.is_absolute() || parent.metadata().ok()?.mode() & 0o077 != 0 {
            return None;
        }
        // A private directory inside the active checkout can still contain
        // project-selected endpoints. Check the supplied and resolved paths,
        // including nested worktrees, without invoking Git or project hooks.
        let supplied = parent;
        let parent = supplied.canonicalize().ok()?;
        for ancestor in std::env::current_dir().ok()?.ancestors() {
            if (supplied.starts_with(ancestor) || parent.starts_with(ancestor))
                && ancestor.join(".git").try_exists().ok()?
            {
                return None;
            }
        }
        let path = parent.join(path.file_name()?);
        let dir = parent.to_str()?;
        if !dir
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        {
            return None;
        }
        // Dedicated local files must be regular and owned by the profile
        // directory owner. Leave all key handling to the SSH implementation.
        let owner = parent.metadata().ok()?.uid();
        for name in ["known_hosts", "identity"] {
            let meta = parent.join(name).symlink_metadata().ok()?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != owner
                || meta.mode() & 0o077 != 0
            {
                return None;
            }
        }
        let meta = path.symlink_metadata().ok()?;
        if meta.uid() != owner || meta.mode() & 0o022 != 0 {
            return None;
        }
        let profile: Value = program::decode_object(program::source(&path).ok()?.0.as_bytes())?;
        let host = profile["host"].as_str()?;
        let account = profile["account"].as_str()?;
        let arch = profile["arch"].as_str()?;
        let port = profile.get("port");
        if profile.as_object()?.len() != 3 + fields.len() + usize::from(port.is_some())
            || fields.iter().any(|field| profile.get(*field).is_none())
            || host.len() > 253
            || !host.split('.').all(|s| {
                label(s)
                    && s.len() <= 63
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && !s.contains('_')
            })
            || !label(account)
            || account.starts_with('-')
            || !label(arch)
        {
            return None;
        }

        let port = match port {
            None => 22,
            Some(p) => u16::try_from(p.as_u64()?).ok().filter(|n| *n > 0)?,
        };
        Some(Self {
            profile,
            port,
            directory: parent,
        })
    }

    pub(crate) fn send(&self, helper: Helper, request: &Value) -> Option<Value> {
        self.send_with(helper, request, |cmd, bytes| {
            exchange(cmd, bytes, DEADLINE, helper.response_limit())
        })
    }

    pub(super) fn send_with(
        &self,
        helper: Helper,
        request: &Value,
        send: impl FnOnce(Command, &[u8]) -> Option<Vec<u8>>,
    ) -> Option<Value> {
        let dir = self.directory.to_str()?;
        let host = self.profile["host"].as_str()?;
        let account = self.profile["account"].as_str()?;
        let mut cmd = Command::new("/usr/bin/ssh");
        cmd.env_clear()
            .current_dir("/")
            .args(["-F", "/dev/null", "-T", "-a", "-x"])
            .args([
                "-oBatchMode=yes",
                "-oConnectionAttempts=1",
                "-oConnectTimeout=5",
            ])
            .args([
                "-oStrictHostKeyChecking=yes",
                "-oUpdateHostKeys=no",
                "-oVerifyHostKeyDNS=no",
            ])
            .args(["-oGlobalKnownHostsFile=/dev/null", "-oCheckHostIP=no"])
            .arg(format!("-oUserKnownHostsFile={dir}/known_hosts"))
            .args([
                "-oIdentitiesOnly=yes",
                "-oIdentityAgent=none",
                "-oPreferredAuthentications=publickey",
            ])
            .arg(format!("-oIdentityFile={dir}/identity"))
            .args([
                "-oClearAllForwardings=yes",
                "-oControlPath=none",
                "-oPermitLocalCommand=no",
            ])
            .arg("-p")
            .arg(self.port.to_string())
            .args(["-l", account, "--", host, helper.command()]);
        let bytes = serde_json::to_vec(request).ok()?;
        if bytes.len() > helper.request_limit() {
            return None;
        }
        let reply = send(cmd, &bytes)?;
        if reply.len() > helper.response_limit() {
            return None;
        }
        let response: Value = program::decode_object(&reply)?;
        (response.get("request")? == request).then_some(response)
    }
}

pub(super) fn exchange(
    mut cmd: Command,
    request: &[u8],
    timeout: Duration,
    limit: usize,
) -> Option<Vec<u8>> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        // The deadline covers a blocked request write as well as a lost reply.
        let mut stdin = child.stdin.take()?;
        let request = request.to_vec();
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                if stdin.write_all(&request).is_err() {
                    return;
                }
                drop(stdin);
                if let Some(bytes) = read(stdout, limit) {
                    let _ = tx.send(bytes);
                }
            })
            .ok()?;
        let bytes = rx
            .recv_timeout(timeout.checked_sub(start.elapsed())?)
            .ok()?;
        while start.elapsed() < timeout {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then_some(bytes);
            }
            thread::sleep(Duration::from_millis(5));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
