//! Bounded server-sent event framing. Each adapter owns the record grammar
//! and signals its terminal explicitly. No bytes may follow that record.
pub(crate) const MAX_RECORD: usize = 64 * 1024;
const MAX_RESPONSE: usize = 1024 * 1024;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(crate) struct Framing {
    total: usize,
    record: usize,
    line: Vec<u8>,
    after_cr: Option<usize>,
    data: String,
    name: Option<String>,
    done: bool,
    failed: bool,
}

impl Framing {
    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        named: bool,
        mut event: impl FnMut(Option<&str>, &str) -> Result<bool>,
    ) -> Result<()> {
        if std::mem::replace(&mut self.failed, true) {
            return Err("closed_stream");
        }
        // A complete usage record before the limit must survive even if the
        // transport coalesces it with the first byte past the limit.
        let accepted = bytes.len().min(MAX_RESPONSE - self.total);
        self.total += accepted;
        for &byte in &bytes[..accepted] {
            // CR ends the line immediately so a failure can still expose
            // its usage. Charge an optional LF to that same record even
            // when the CR closed it at the end of the previous chunk.
            if let Some(length) = self.after_cr.take()
                && byte == b'\n'
            {
                if length == MAX_RECORD {
                    return Err("record_limit");
                }
                if self.record != 0 {
                    self.record += 1;
                }
                continue;
            }
            if self.done {
                return Err("after_done");
            }
            if self.record == MAX_RECORD {
                return Err("record_limit");
            }
            self.record += 1;
            match byte {
                b'\r' => {
                    self.after_cr = Some(self.record);
                    self.end_line(named, &mut event)?;
                }
                b'\n' => self.end_line(named, &mut event)?,
                _ => self.line.push(byte),
            }
        }
        if accepted < bytes.len() {
            return Err("response_limit");
        }
        self.failed = false;
        Ok(())
    }

    fn end_line(
        &mut self,
        named: bool,
        event: &mut impl FnMut(Option<&str>, &str) -> Result<bool>,
    ) -> Result<()> {
        let line = str::from_utf8(&self.line).map_err(|_| "invalid_utf8")?;
        if line.is_empty() {
            self.record = 0;
            if self.data.pop().is_some() {
                self.done = event(self.name.take().as_deref(), &self.data)?;
                self.data.clear();
            } else if self.name.is_some() {
                return Err("missing_event_data");
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
            self.data.push('\n');
        } else if line == "data" {
            self.data.push('\n');
        } else if named && let Some(value) = line.strip_prefix("event:") {
            if self.name.is_some() {
                return Err("duplicate_event_name");
            }
            self.name = Some(value.strip_prefix(' ').unwrap_or(value).into());
        } else if !line.starts_with(':') {
            return Err("unsupported_sse_field");
        }
        self.line.clear();
        Ok(())
    }

    pub(crate) fn cancel(&mut self) {
        self.failed = true;
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.failed || !self.done {
            return Err("interrupted");
        }
        Ok(())
    }
}
