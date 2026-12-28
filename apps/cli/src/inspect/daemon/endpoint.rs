//! The launch lock lives on the private socket directory. SQLite keeps its
//! independent state lock, also used by foreground CLI sessions.
use super::{Options, Result, Session, Target};
use kaji_runtime::{program::decode_object, protocol::MAX_BYTES};
use rustix::process::geteuid;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File, Metadata, TryLockError},
    io::{self, ErrorKind},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        io::AsFd,
    },
    path::{Path, PathBuf},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

pub(super) struct Endpoint {
    dir: File,
    pub path: PathBuf,
}

fn location(path: &Path) -> Result<PathBuf> {
    let parent = path.parent().ok_or("missing parent")?.canonicalize()?;
    Ok(parent.join(path.file_name().ok_or("missing directory name")?))
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

pub(super) fn peer(stream: &UnixStream) -> Result<i32> {
    let credentials = stream.peer_cred()?;
    if credentials.uid() != geteuid().as_raw() {
        return Err("unexpected socket user".into());
    }
    credentials
        .pid()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| "missing peer process".into())
}

impl Endpoint {
    pub fn open(options: &Options) -> Result<Self> {
        let dir = location(&options.socket)?;
        let state = location(&options.state)?;
        let root = env::current_dir()?.canonicalize()?;
        if dir.starts_with(&root)
            || root.starts_with(&dir)
            || root.starts_with(&state)
            || dir.starts_with(&state)
            || state.starts_with(&dir)
            || state.starts_with(&root)
        {
            return Err("use separate directories outside the checkout".into());
        }
        let path = dir.join("owner.sock");
        if path.as_os_str().len() >= 108 {
            return Err("socket path is too long".into());
        }
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        let dir = File::options()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW).bits() as i32,
            )
            .open(&dir)?;
        let meta = dir.metadata()?;
        if meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err("socket directory must be private".into());
        }
        Ok(Self { dir, path })
    }

    pub fn try_lock(&self) -> Result<Option<File>> {
        match self.dir.try_lock() {
            Ok(()) => Ok(Some(self.dir.try_clone()?)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn require_lock(&self) -> Result<()> {
        let inherited = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        if !same(&self.dir.metadata()?, &inherited.metadata()?) {
            return Err("missing launch lock".into());
        }
        inherited.try_lock()?;
        Ok(())
    }

    fn socket(&self) -> Result<Option<Metadata>> {
        if !same(
            &self.dir.metadata()?,
            &self
                .path
                .parent()
                .ok_or("missing parent")?
                .symlink_metadata()?,
        ) {
            return Err("socket directory changed".into());
        }
        match self.path.symlink_metadata() {
            Ok(m)
                if m.file_type().is_socket() && m.uid() == geteuid().as_raw() && m.nlink() == 1 =>
            {
                Ok(Some(m))
            }
            Ok(_) => Err("unexpected socket entry".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn probe(
        &self,
        options: &Options,
        launch_lock: Option<&File>,
    ) -> Result<Option<Value>> {
        let Some(before) = self.socket()? else {
            return Ok(None);
        };
        let mut stream = match UnixStream::connect(&self.path).await {
            Ok(stream) => stream,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                if launch_lock.is_some() {
                    self.cleanup(&before)?;
                }
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        let pid = peer(&stream)?;
        let hello = concat!(
            r#"{"id":"start","body":{"op":"hello","major":1,"minor":0,"required":["control"]}}"#,
            "\n"
        );
        stream.write_all(hello.as_bytes()).await?;
        let mut line = Vec::new();
        BufReader::new(stream)
            .take(MAX_BYTES as u64)
            .read_until(b'\n', &mut line)
            .await?;
        let response = decode_object(line.strip_suffix(b"\n").ok_or("missing owner greeting")?)
            .ok_or("invalid owner greeting")?;
        let ok = &response["ok"];
        let session = ok["session"].as_str().ok_or("missing session")?.parse()?;
        let instance = ok["instance"].as_str().ok_or("missing instance")?;
        if response["id"] != "start"
            || response.get("error").is_some()
            || ok["major"] != 1
            || ok["minor"] != 0
            || ok["max_bytes"] != MAX_BYTES
            || ok["features"] != json!(["control"])
            || instance.len() != 16
            || !instance
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || matches!(options.target, Target::Existing(id) if session != id)
        {
            return Err("incompatible session owner".into());
        }
        Session::check_binding(options.session(Target::Existing(session))?).await?;
        Ok(Some(
            json!({"session":session.to_string(), "instance":instance, "pid":pid}),
        ))
    }

    pub fn bound(&self) -> Result<Metadata> {
        self.socket()?.ok_or_else(|| "missing bound socket".into())
    }

    pub fn cleanup(&self, original: &Metadata) -> Result<()> {
        if self.socket()?.is_some_and(|m| same(&m, original)) {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}
