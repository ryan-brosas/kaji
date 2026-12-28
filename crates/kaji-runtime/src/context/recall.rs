//! A bounded scan of already returned pages. The turn is small enough to
//! rebuild this view on every request without another copy of the evidence.
use crate::{
    journal::Journal,
    session::{Cursor, Error, EvidenceId, SessionId, TurnId},
};

const EXCERPT: usize = 256;
const PAGE: usize = 4;

/// One operation against the selected turn. A link conveys no authority.
pub enum Recall {
    /// Continue after a previous page's last match, or start at the newest read.
    Search { after: Option<String> },
    /// Return exactly one original read or fail if its text exceeds the budget.
    Follow { link: String, max_bytes: usize },
}

/// Private source text and its half-open UTF-8 byte range in the original file.
#[derive(Debug, PartialEq, Eq)]
pub struct RecallHit {
    pub evidence: EvidenceId,
    pub path: String,
    pub revision: String,
    pub first: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// Some of the stored read was omitted from this excerpt.
    pub truncated: bool,
    /// The original read reached end of file.
    pub complete: bool,
    pub link: String,
}

impl RecallHit {
    pub(crate) fn slice(
        &mut self,
        offset: usize,
        max_bytes: usize,
    ) -> Result<Option<usize>, Error> {
        if !self.text.is_char_boundary(offset) {
            return Err(Error::Denied);
        }
        let end = self.text.floor_char_boundary(offset + max_bytes);
        if end <= offset {
            return Err(Error::Conflict);
        }
        let more = end < self.text.len();
        self.first += self.text[..offset].bytes().filter(|&b| b == b'\n').count();
        self.end = self.start + end;
        self.start += offset;
        self.truncated = offset != 0 || more;
        self.text.truncate(end);
        self.text.drain(..offset);
        Ok(more.then_some(end))
    }
}

/// Coverage is limited to returned reads in the selected turn, including folds.
#[derive(Debug, PartialEq, Eq)]
pub struct RecallPage {
    pub scanned: usize,
    pub hits: Vec<RecallHit>,
    pub next: Option<String>,
}

impl Recall {
    pub(crate) fn validate(&self, query: &str) -> Result<(), Error> {
        if query.trim().is_empty() || query.len() > 128 {
            return Err(Error::Denied);
        }
        let link = match self {
            Self::Search { after } => after.as_ref(),
            Self::Follow { link, max_bytes } => {
                if !(1..=8192).contains(max_bytes) {
                    return Err(Error::Denied);
                }
                Some(link)
            }
        };
        if link.is_some_and(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit())) {
            return Err(Error::ExpiredCursor);
        }
        Ok(())
    }

    pub(crate) fn read(
        self,
        owner: (SessionId, TurnId),
        journal: &Journal,
        query: &str,
        answer: Option<&Cursor>,
    ) -> Result<RecallPage, Error> {
        let reads = journal.turn.returned_reads()?;
        let mut page = RecallPage {
            scanned: reads.len(),
            hits: Vec::new(),
            next: None,
        };
        let cursor = journal.snapshot().cursor;
        let mut after = match &self {
            Self::Search { after } => after.as_deref(),
            Self::Follow { .. } => None,
        };
        for (evidence, read) in reads.into_iter().rev() {
            let (Some(text), [span]) = (&read.text, read.items.as_slice()) else {
                return Err(Error::Conflict);
            };
            let Some(at) = text.find(query) else { continue };
            let mut hash = blake3::Hasher::new_derive_key("kaji private read recall v1");
            // A historical projection can coincide with an earlier live head.
            // Keep those links separate without changing active-turn links.
            if let Some(at) = answer {
                serde_json::to_writer(&mut hash, at).map_err(|_| Error::Conflict)?;
            }
            serde_json::to_writer(&mut hash, &(owner, &cursor, query, evidence, read))
                .map_err(|_| Error::Conflict)?;
            let link = hash.finalize().to_hex().to_string();
            if let Some(previous) = after {
                if previous == link {
                    after = None;
                }
                continue;
            }
            let (start, end) = match &self {
                Self::Follow {
                    link: wanted,
                    max_bytes,
                } => {
                    if wanted != &link {
                        continue;
                    }
                    if text.len() > *max_bytes {
                        return Err(Error::Conflict);
                    }
                    (0, text.len())
                }
                Self::Search { .. } => {
                    if page.hits.len() == PAGE {
                        page.next = page.hits.last().map(|hit| hit.link.clone());
                        break;
                    }
                    // Align the preview to UTF-8 while retaining the whole match.
                    let start = text.ceil_char_boundary(
                        at.saturating_sub(64)
                            .min(text.len().saturating_sub(EXCERPT)),
                    );
                    (start, text.floor_char_boundary(start + EXCERPT))
                }
            };
            page.hits.push(RecallHit {
                evidence,
                path: span.path.clone(),
                revision: span.revision.clone(),
                first: span.line + text[..start].bytes().filter(|&b| b == b'\n').count(),
                start: span.start + start,
                end: span.start + end,
                text: text[start..end].to_owned(),
                truncated: end - start < text.len(),
                complete: read.complete,
                link,
            });
            if matches!(self, Self::Follow { .. }) {
                return Ok(page);
            }
        }
        if after.is_some() || matches!(self, Self::Follow { .. }) {
            return Err(Error::ExpiredCursor);
        }
        Ok(page)
    }
}
