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
            .send(std::mem::take(&mut self.bytes))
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
