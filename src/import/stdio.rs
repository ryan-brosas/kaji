//! One synchronous client per private PID namespace. Every request expects
//! exactly one bounded response. Unsupported reverse requests fail closed.
use super::Result;
use kaji_runtime::program::decode_object;
use serde_json::{Value, json};
use std::{
    fs::Permissions,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const FRAME: usize = 32 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

pub(super) struct Peer {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: u32,
}

impl Peer {
    fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message).map_err(|_| "invalid_request")?;
        bytes.push(b'\n');
        if bytes.len() > FRAME {
            return Err("frame_limit");
        }
        self.stdin.write_all(&bytes).map_err(|_| "disconnected")
    }

    pub(super) fn initialized(&mut self) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        let mut line = Vec::new();
        self.stdout
            .by_ref()
            .take((FRAME + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| "disconnected")?;
        if line.len() > FRAME {
            return Err("frame_limit");
        }
        if !line.ends_with(b"\n") {
            return Err("disconnected");
        }
        let mut reply = decode_object(&line).ok_or("invalid_frame")?;
        if reply["jsonrpc"] != "2.0"
            || reply["id"] != self.id
            || reply.as_object().is_none_or(|o| o.len() != 3)
        {
            return Err("unexpected_message");
        }
        if let Some(error) = reply.get("error")
            && error["code"].is_i64()
            && error["message"].is_string()
        {
            return Err("rpc_error");
        }
        if !reply["result"].is_object() {
            return Err("invalid_result");
        }
        Ok(reply["result"].take())
    }
}

pub(super) fn session(
    parent: &Path,
    image: Vec<u8>,
    run: impl FnOnce(&mut Peer) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    let start = Instant::now();
    // Stage only the bytes covered by the pin, under the private profile.
    // Keep all three stdio descriptors usable during sandbox setup.
    let python = image.starts_with(b"#!");
    let mut file = tempfile::Builder::new()
        .prefix(".kaji-import-")
        .tempfile_in(parent)
        .map_err(|_| "staging")?;
    file.write_all(&image).map_err(|_| "staging")?;
    drop(image);
    file.as_file()
        .set_permissions(Permissions::from_mode(0o500))
        .map_err(|_| "staging")?;
    let staged = file.into_temp_path();

    // Timeout runs as PID 1 so exiting also destroys detached descendants.
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args(["--unshare-all", "--unshare-user", "--disable-userns"])
        .args(["--new-session", "--as-pid-1", "--die-with-parent"])
        .args(["--hostname", "kaji", "--cap-drop", "ALL", "--clearenv"])
        .args(["--ro-bind", "/usr/bin", "/usr/bin"])
        .args(["--ro-bind", "/usr/lib", "/usr/lib"])
        .args(["--ro-bind-try", "/usr/lib64", "/usr/lib64"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib64", "/lib64"])
        .args(["--dir", "/work", "--chdir", "/work"])
        .args(["--dev-bind", "/dev/null", "/dev/null"])
        .arg("--ro-bind")
        .arg(&staged)
        .arg("/server")
        .args(["--remount-ro", "/", "--", "/usr/bin/prlimit"])
        .args(["--core=0", "--cpu=2", "--as=268435456"])
        .args(["--fsize=0", "--nproc=32", "--nofile=64"])
        .args(["--", "/usr/bin/timeout", "--foreground"])
        .args(["--signal=KILL", "3s", "/usr/bin/env", "-i"]);
    if python {
        command.args(["/usr/bin/python3", "-I", "-B", "-S"]);
    }
    let mut child = command
        .arg("/server")
        .spawn()
        .map_err(|_| "sandbox_unavailable")?;
    let result = (|| {
        let mut peer = Peer {
            stdin: child.stdin.take().ok_or("transport")?,
            stdout: BufReader::new(child.stdout.take().ok_or("transport")?),
            id: 0,
        };
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                let result = run(&mut peer);
                drop(peer.stdin);
                // Only a clean EOF after the last response can publish success.
                let result = result.and_then(|value| match peer.stdout.fill_buf() {
                    Ok([]) => Ok(value),
                    _ => Err("unexpected_message"),
                });
                let _ = tx.send(result);
            })
            .map_err(|_| "transport")?;
        let response = rx
            .recv_timeout(DEADLINE.saturating_sub(start.elapsed()))
            .map_err(|_| "timeout")?;
        while start.elapsed() < DEADLINE {
            if let Some(status) = child.try_wait().map_err(|_| "transport")? {
                if !status.success() && start.elapsed() >= Duration::from_secs(3) {
                    return Err("timeout");
                }
                if !status.success() && response.is_ok() {
                    return Err("server_failed");
                }
                return response;
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err("timeout")
    })();
    if result.is_err() && child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        child.wait().map_err(|_| "cleanup_unconfirmed")?;
    }
    staged.close().map_err(|_| "cleanup_unconfirmed")?;
    result
}
