//! A bounded scan of already returned pages. The turn is small enough to
//! rebuild this view on every request without another copy of the evidence.
use crate::{
    journal::Journal,
    session::{Cursor, Error, EvidenceId, SessionId, TurnId},
};

const EXCERPT: usize = 256;
const PAGE: usize = 4;

/// Select matching behavior without changing the default literal search.
#[derive(Clone, Copy)]
pub enum RecallQuery<'a> {
    /// A case-sensitive substring.
    Literal(&'a str),
    /// All alphanumeric words in any order within one excerpt. ASCII case is ignored.
    Terms(&'a str),
}

pub(crate) struct Matcher {
    query: String,
    terms: Vec<String>,
}

fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let separator = |ch: char| !ch.is_alphanumeric();
    let mut offset = 0;
    text.split_inclusive(separator).filter_map(move |part| {
        let start = offset;
        offset += part.len();
        let word = part.trim_end_matches(separator);
        (!word.is_empty()).then_some((start, word))
    })
}

impl Matcher {
    fn new(query: RecallQuery<'_>) -> Result<Self, Error> {
        let (RecallQuery::Literal(raw) | RecallQuery::Terms(raw)) = query;
        if raw.len() > 128 || raw.trim().is_empty() {
            return Err(Error::Denied);
        }
        let mut terms = Vec::new();
        if matches!(query, RecallQuery::Terms(_)) {
            terms.extend(words(raw).map(|(_, word)| word.to_ascii_lowercase()));
            terms.sort_unstable();
            terms.dedup();
            if terms.is_empty() {
                return Err(Error::Denied);
            }
        }
        Ok(Self {
            query: raw.to_owned(),
            terms,
        })
    }

    fn locate(&self, text: &str) -> Option<std::ops::Range<usize>> {
        if self.terms.is_empty() {
            let at = text.find(&self.query)?;
            return Some(at..at + self.query.len());
        }
        // For each possible end, the latest start for each word gives the
        // narrowest complete window. No word can come from another read.
        let mut latest = vec![None; self.terms.len()];
        for (at, word) in words(text) {
            let Some(i) = self
                .terms
                .iter()
                .position(|term| word.eq_ignore_ascii_case(term))
            else {
                continue;
            };
            latest[i] = Some(at);
            let end = at + word.len();
            if let Some(start) = latest.iter().copied().min().flatten()
                && end - start <= EXCERPT
            {
                return Some(start..end);
            }
        }
        None
    }
}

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
    pub(crate) fn validate(&self, query: RecallQuery<'_>) -> Result<Matcher, Error> {
        let matcher = Matcher::new(query)?;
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
        Ok(matcher)
    }

    pub(crate) fn read(
        self,
        owner: (SessionId, TurnId),
        journal: &Journal,
        matcher: &Matcher,
        answer: Option<&Cursor>,
    ) -> Result<RecallPage, Error> {
        let mut reads = journal.turn.returned_reads()?;
        // IDs follow settlement time. Direct siblings can appear in the
        // opposite order in the completed exchange.
        reads.sort_unstable_by_key(|(id, _)| id.0);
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
            let Some(found) = matcher.locate(text) else {
                continue;
            };
            let mut hash = blake3::Hasher::new_derive_key(if matcher.terms.is_empty() {
                "kaji private read recall v1"
            } else {
                "kaji private read term recall v1"
            });
            // A historical projection can coincide with an earlier live head.
            // Keep those links separate without changing active-turn links.
            if let Some(at) = answer {
                serde_json::to_writer(&mut hash, at).map_err(|_| Error::Conflict)?;
            }
            serde_json::to_writer(&mut hash, &(owner, &cursor, &matcher.query, evidence, read))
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
                        found
                            .start
                            .saturating_sub(64)
                            .max(found.end.saturating_sub(EXCERPT))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_require_whole_words_within_one_utf8_excerpt() {
        let query = Matcher::new(RecallQuery::Terms("B_é b")).unwrap();
        let exact = format!("é{}b", " ".repeat(EXCERPT - 3));
        assert_eq!(query.locate(&exact), Some(0..EXCERPT));
        let wide = format!("é{}b", " ".repeat(EXCERPT - 2));
        assert_eq!(query.locate(&wide), None);
        // A later occurrence can bring the whole match into view.
        assert_eq!(
            query.locate(&format!("{wide}_é")),
            Some(EXCERPT..EXCERPT + 4)
        );
        for text in ["é beta", "É B", "aé B", "é1 B"] {
            assert_eq!(query.locate(text), None);
        }
        for raw in ["", "___", &"x".repeat(129)] {
            assert!(matches!(
                Matcher::new(RecallQuery::Terms(raw)),
                Err(Error::Denied)
            ));
        }
        assert!(Matcher::new(RecallQuery::Literal("___")).is_ok());
    }
}
