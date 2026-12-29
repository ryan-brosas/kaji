use super::{
    Action, Fault, Page, Partial, READ_BUDGET as BYTES, Read, Span,
    workspace::{Local, Source},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const CALLS: usize = 32;

pub(super) trait Files: Send + Sync {
    fn files(&self, cancel: &CancellationToken) -> Result<(Vec<String>, bool), Fault>;
    fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        cancel: &CancellationToken,
    ) -> Result<Source, Fault>;
}
impl Files for Local {
    fn files(&self, cancel: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        self.files(cancel)
    }
    fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        cancel: &CancellationToken,
    ) -> Result<Source, Fault> {
        self.source(path, remaining, cancel)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
enum Reference {
    File(Span),
    Offset(Span),
    Search {
        key: String,
        path: String,
        digest: [u8; 32],
        offset: usize,
    },
}

// Older checkpoints stored only the page digest. It suffices for a read,
// but cannot prove that a search still covers the same files.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
enum Proof {
    Read([u8; 32]),
    PairedRead {
        page: [u8; 32],
        request: [u8; 32],
    },
    Search {
        page: [u8; 32],
        find: bool,
        arguments: String,
        coverage: [u8; 32],
    },
}

/// Trusted checkpoint from this turn's journal. It grants no filesystem
/// access. Every resumed reference still passes through the current Files.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ledger {
    refs: BTreeMap<String, Reference>,
    pages: Vec<Proof>,
    calls: usize,
    remaining: usize,
    /// Binds prepaid guest work after a partial settlement or an owner stop.
    #[cfg(feature = "guest")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reserved_lane: Option<[u8; 32]>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            refs: BTreeMap::new(),
            pages: Vec::new(),
            calls: 0,
            remaining: BYTES,
            #[cfg(feature = "guest")]
            reserved_lane: None,
        }
    }
}

fn page_digest(page: &Page) -> Result<[u8; 32], Fault> {
    let data = serde_json::to_vec(page).map_err(|_| Fault::Denied)?;
    Ok(*blake3::hash(&data).as_bytes())
}

// Resolve every caller-supplied handle before any operation can start.
enum Prepared {
    Read {
        request: Read,
        span: Span,
        continued: bool,
    },
    Scan {
        arguments: String,
        glob: Option<globset::GlobMatcher>,
        query: Option<String>,
        file: Option<Span>,
        key: String,
        resume: Option<(String, [u8; 32], usize)>,
    },
}

// Leave room for the catalog and conversation in a 6,400-byte projection.
// Count JSON string escapes twice (page text inside tool message content).
// Select whole lines before issuing the page, so its evidence stays exact.
const MODEL_TEXT_TARGET: usize = 2560;
fn model_read_len(text: &str, count: usize) -> Result<usize, Fault> {
    let mut remaining = MODEL_TEXT_TARGET;
    let mut bytes = 0;
    for line in text.split_inclusive('\n').take(count) {
        // Keep a single long line when it fits the physical page. The
        // request renderer still enforces the full projection limit.
        if bytes == 0 && line.len() > 8192 {
            return Err(Fault::Limit);
        }
        if bytes > 0 && line.len() > remaining {
            break;
        }
        let cost = line
            .bytes()
            .map(|byte| match byte {
                b'"' | b'\\' => 4,
                b'\n' | b'\r' | b'\t' | 8 | 12 => 3,
                0..=31 => 7,
                _ => 1,
            })
            .sum::<usize>();
        if bytes > 0 && cost > remaining {
            break;
        }
        remaining = remaining.saturating_sub(cost);
        bytes += line.len();
    }
    Ok(bytes)
}

/// A synchronous, single-turn catalog. Run filesystem operations on a blocking worker.
pub struct Inspector {
    files: std::sync::Arc<dyn Files>,
    cancel: CancellationToken,
    scope: RandomState,
    model_pages: bool,
    pub(crate) grants: crate::inspector::Grants,
    ledger: Ledger,
}
impl Inspector {
    pub fn open(root: &Path, allowed: Vec<String>) -> Result<Self, Fault> {
        Ok(Self::new(Box::new(Local::open(root, allowed)?)))
    }
    pub(crate) fn open_bound(
        root: &Path,
        allowed: Vec<String>,
        state: Option<&Path>,
        allow_directories: bool,
        digest: &mut blake3::Hasher,
    ) -> Result<Self, Fault> {
        let local = Local::open(root, allowed)?;
        local.bind(root, state, allow_directories, digest)?;
        Ok(Self::new(Box::new(local)))
    }

    pub(super) fn new(files: Box<dyn Files>) -> Self {
        Self {
            files: files.into(),
            cancel: CancellationToken::new(),
            scope: RandomState::new(),
            model_pages: false,
            grants: Default::default(),
            ledger: Ledger::default(),
        }
    }
    pub(crate) fn for_model(mut self) -> Self {
        self.model_pages = true;
        self
    }

    #[cfg(feature = "guest")]
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(crate) fn set_cancel(&mut self, token: CancellationToken) {
        self.cancel = token;
    }

    /// The owner calls this only when starting a distinct turn.
    pub(crate) fn reset(&mut self) {
        self.ledger = Ledger::default();
        self.scope = RandomState::new();
    }

    pub(crate) fn ledger(&self) -> Ledger {
        self.ledger.clone()
    }

    pub(crate) fn restore(&mut self, ledger: Ledger) -> Result<(), Fault> {
        // At most 32 file hits and one continuation per attempted operation.
        if ledger.calls > CALLS
            || ledger.pages.len() > ledger.calls
            || ledger.refs.len() > ledger.calls * 33
            || ledger.remaining > BYTES
        {
            return Err(Fault::Limit);
        }
        #[cfg(feature = "guest")]
        if ledger.has_reservation() && ledger.pages.len() >= ledger.calls {
            return Err(Fault::Denied);
        }
        if self.ledger != Ledger::default() {
            return Err(Fault::Stale);
        }
        for proof in &ledger.pages {
            if let Proof::Search {
                find, arguments, ..
            } = proof
            {
                ledger.validate(if *find { "find" } else { "grep" }, arguments)?;
            }
        }
        for (handle, reference) in &ledger.refs {
            let valid = match reference {
                Reference::File(span) | Reference::Offset(span) => {
                    span.handle == *handle
                        && !span.path.is_empty()
                        && span.path.len() < 4096
                        && !span.revision.is_empty()
                        && span.revision.len() <= 256
                        && span.line > 0
                        && span.start <= span.end
                        && span.end <= 1024 * 1024
                }
                Reference::Search {
                    key, path, offset, ..
                } => {
                    !key.is_empty()
                        && key.len() <= 1024
                        && !path.is_empty()
                        && path.len() < 4096
                        && *offset <= 1024 * 1024
                }
            };
            if !valid
                || handle.len() != 17
                || !handle.starts_with('r')
                || !handle[1..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Fault::Denied);
            }
        }
        self.ledger = ledger;
        Ok(())
    }

    pub(crate) fn revalidate<'a>(
        &mut self,
        pages: impl IntoIterator<Item = &'a Page>,
    ) -> Result<(), Fault> {
        let mut full_scan = None;
        for page in pages {
            self.check_page(page, &mut full_scan)?;
        }
        Ok(())
    }

    fn check_page(&mut self, page: &Page, full_scan: &mut Option<[u8; 32]>) -> Result<(), Fault> {
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        if page.items.len() > 32 || page.text.as_ref().is_some_and(|s| s.len() > 8192) {
            return Err(Fault::Denied);
        }
        let digest = page_digest(page)?;
        for span in &page.items {
            if !matches!(self.ledger.refs.get(&span.handle), Some(Reference::File(issued)) if issued == span)
            {
                return Err(Fault::Denied);
            }
        }
        if let Some(text) = &page.text {
            let [span] = page.items.as_slice() else {
                return Err(Fault::Denied);
            };
            if !self.ledger.has_read(digest) {
                return Err(Fault::Denied);
            }
            let source = self.source(&span.path, Some(&span.revision))?;
            if source.text.get(span.start..span.end) != Some(text.as_str()) {
                return Err(Fault::Stale);
            }
        } else {
            self.recheck_search(page, digest, full_scan)?;
        }
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        Ok(())
    }

    fn recheck_search(
        &mut self,
        page: &Page,
        digest: [u8; 32],
        full_scan: &mut Option<[u8; 32]>,
    ) -> Result<(), Fault> {
        // Two misses can serialize identically. Check every matching proof,
        // including file-scoped searches over different sources.
        let mut found = false;
        if self.ledger.has_read(digest) {
            return Err(Fault::Denied);
        }
        for proof in &self.ledger.pages {
            let Proof::Search {
                page: issued,
                find,
                arguments,
                coverage,
            } = proof
            else {
                continue;
            };
            if *issued != digest {
                continue;
            }
            found = true;
            let name = if *find { "find" } else { "grep" };
            let request = self.ledger.prepare(name, arguments)?;
            // A complete, unfiltered traversal covers the same names and file
            // revisions for every query in this pass. Never reuse a partial,
            // scoped or paginated scan, or carry coverage across dispatches.
            let full = page.complete
                && page.partial.is_empty()
                && matches!(
                    &request,
                    Prepared::Scan {
                        glob: None,
                        file: None,
                        resume: None,
                        ..
                    }
                );
            if full && full_scan.as_ref() == Some(coverage) {
                continue;
            }
            // Reuse the bounded scan with isolated handles. Only physical I/O
            // is charged to the turn, including when the scan fails.
            let mut check = self.isolated(self.ledger.remaining);
            let result = check.run(request);
            self.ledger.remaining = check.ledger.remaining;
            let observed = result?;
            if observed.partial.contains(&Partial::SourceLimit)
                && !page.partial.contains(&Partial::SourceLimit)
            {
                return Err(Fault::Limit);
            }
            let [
                Proof::Search {
                    coverage: current, ..
                },
            ] = check.ledger.pages.as_slice()
            else {
                return Err(Fault::Denied);
            };
            if current != coverage || observed.partial != page.partial {
                return Err(Fault::Stale);
            }
            if full {
                *full_scan = Some(*current);
            }
        }
        if found { Ok(()) } else { Err(Fault::Denied) }
    }

    fn isolated(&self, allowance: usize) -> Self {
        Self {
            files: self.files.clone(),
            cancel: self.cancel.clone(),
            scope: RandomState::new(),
            model_pages: self.model_pages,
            grants: Default::default(),
            ledger: Ledger {
                remaining: allowance,
                ..Ledger::default()
            },
        }
    }

    pub fn calls(&self) -> usize {
        self.ledger.calls
    }
    pub fn bytes_read(&self) -> usize {
        BYTES - self.ledger.remaining
    }
    pub fn cancellation(&self) -> impl Fn() + Send + Sync + use<> {
        let cancel = self.cancel.clone();
        move || cancel.cancel()
    }
    fn token(&self) -> String {
        format!("r{:016x}", self.scope.hash_one(self.ledger.refs.len()))
    }
    fn source(&mut self, path: &str, expected: Option<&str>) -> Result<Source, Fault> {
        let source = self
            .files
            .source(path, &mut self.ledger.remaining, &self.cancel)?;
        if expected.is_some_and(|r| r != source.revision) {
            return Err(Fault::Stale);
        }
        Ok(source)
    }

    // Only a previously issued find result identifies an outline candidate.
    // Reopen through the original grant and debit the physical byte allowance.
    #[cfg(feature = "deepseek")]
    pub(crate) fn discovered_rust(&mut self, handle: &str) -> Result<Option<String>, Fault> {
        let Some(Reference::File(span)) = self.ledger.refs.get(handle) else {
            return Ok(None);
        };
        if span.start != 0 || span.end != 0 || !span.path.ends_with(".rs") {
            return Ok(None);
        }
        // Optional navigation must leave headroom for actual reads. Local
        // sources reject larger files before opening them for content.
        const LIMIT: usize = 16 * 1024;
        if self.ledger.remaining < BYTES / 2 {
            return Ok(None);
        }
        let mut remaining = LIMIT;
        let source = self.files.source(&span.path, &mut remaining, &self.cancel);
        self.ledger.remaining -= LIMIT - remaining;
        match source {
            Ok(s) if s.revision == span.revision => Ok(Some(s.text)),
            Ok(_) => Err(Fault::Stale),
            Err(Fault::Limit) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn charge_call(&mut self) -> Result<(), Fault> {
        #[cfg(feature = "guest")]
        if self.has_reservation() {
            return Err(Fault::Denied);
        }
        if self.ledger.calls >= CALLS {
            return Err(Fault::Limit);
        }
        self.ledger.calls += 1;
        Ok(())
    }

    pub(crate) fn duplicates(&mut self, raw: &str) -> Result<crate::inspector::Duplicates, Fault> {
        self.charge_call()?;
        self.read_duplicates(raw)
    }

    fn read_duplicates(&self, raw: &str) -> Result<crate::inspector::Duplicates, Fault> {
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        self.grants
            .inspector
            .as_ref()
            .ok_or(Fault::Denied)?
            .read(raw)
            .map_err(|_| Fault::Denied)
    }

    pub fn execute(&mut self, name: &str, raw: &str) -> Result<Page, Fault> {
        self.charge_call()?;
        let request = self.ledger.prepare(name, raw)?;
        self.dispatch(request)
    }
}

impl Ledger {
    /// Rechecking committed pages spends bytes without issuing a tool call
    /// or returning any new handles.
    pub(crate) fn recheck_bytes(&self, after: &Self) -> Option<usize> {
        if self.calls != after.calls || after.remaining >= self.remaining {
            return None;
        }
        Some(self.remaining - after.remaining)
    }

    pub(crate) fn charge_recheck(&mut self, bytes: usize) -> Result<(), Fault> {
        if bytes == 0 || self.remaining > BYTES {
            return Err(Fault::Denied);
        }
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Fault::Limit)?;
        Ok(())
    }

    /// Resolve all direct siblings against one frozen handle set before dispatch.
    pub(crate) fn validate(&self, name: &str, raw: &str) -> Result<(), Fault> {
        self.prepare(name, raw).map(drop)
    }

    fn prepare(&self, name: &str, raw: &str) -> Result<Prepared, Fault> {
        let (glob, query, file, key, after) = match Action::parse(name, raw)? {
            Action::Read(request) => {
                let (span, continued) = match self.refs.get(&request.handle) {
                    Some(Reference::File(s)) => (s.clone(), false),
                    Some(Reference::Offset(s)) if request.line.is_none() => (s.clone(), true),
                    _ => return Err(Fault::Denied),
                };
                return Ok(Prepared::Read {
                    request,
                    span,
                    continued,
                });
            }
            Action::Find(a) => {
                let glob = globset::GlobBuilder::new(&a.glob)
                    .literal_separator(true)
                    .build()
                    .map_err(|_| Fault::Denied)?
                    .compile_matcher();
                (Some(glob), None, None, format!("find:{}", a.glob), a.after)
            }
            Action::Grep(a) => {
                let file = match a.file {
                    Some(handle) => match self.refs.get(&handle) {
                        Some(Reference::File(span)) => Some(span.clone()),
                        _ => return Err(Fault::Denied),
                    },
                    None => None,
                };
                let key = format!("grep:{:?}:{}", file.as_ref().map(|s| &s.handle), a.query);
                (None, Some(a.query), file, key, a.after)
            }
        };
        let resume = match after {
            Some(handle) => match self.refs.get(&handle) {
                Some(Reference::Search {
                    key: original,
                    path,
                    digest,
                    offset,
                }) if original == &key => Some((path.clone(), *digest, *offset)),
                _ => return Err(Fault::Denied),
            },
            None => None,
        };
        Ok(Prepared::Scan {
            arguments: raw.into(),
            glob,
            query,
            file,
            key,
            resume,
        })
    }
}

impl Inspector {
    // Admission has charged the call and resolved all input handles.
    // Charge the bytes on any outcome, but publish only a complete reply.
    fn dispatch(&mut self, request: Prepared) -> Result<Page, Fault> {
        let mut attempt = self.isolated(self.ledger.remaining);
        let result = attempt.run(request);
        self.ledger.remaining = attempt.ledger.remaining;
        let page = result?;
        self.ledger.refs.extend(attempt.ledger.refs);
        self.ledger.pages.extend(attempt.ledger.pages);
        Ok(page)
    }

    fn run(&mut self, request: Prepared) -> Result<Page, Fault> {
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        let start = Instant::now();
        let (result, proof) = match request {
            Prepared::Read {
                request,
                span,
                continued,
            } => {
                let page = self.read(request, span, continued)?;
                let proof = Proof::Read(page_digest(&page)?);
                (page, proof)
            }
            Prepared::Scan {
                arguments,
                glob,
                query,
                file,
                key,
                resume,
            } => {
                let find = glob.is_some();
                let (page, coverage) =
                    self.scan(glob, query.as_deref(), file, &key, resume, start)?;
                let proof = Proof::Search {
                    page: page_digest(&page)?,
                    find,
                    arguments,
                    coverage,
                };
                (page, proof)
            }
        };
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err(Fault::Limit);
        }
        self.ledger.pages.push(proof);
        Ok(result)
    }

    fn scan(
        &mut self,
        glob: Option<globset::GlobMatcher>,
        query: Option<&str>,
        file: Option<Span>,
        key: &str,
        resume: Option<(String, [u8; 32], usize)>,
        start: Instant,
    ) -> Result<(Page, [u8; 32]), Fault> {
        let (names, complete) = match &file {
            Some(span) => (vec![span.path.clone()], true),
            None => self.files.files(&self.cancel)?,
        };
        let mut page = Page {
            items: vec![],
            text: None,
            complete,
            partial: if complete {
                vec![]
            } else {
                vec![Partial::Discovery]
            },
            next: None,
        };
        let mut prefix = blake3::Hasher::new();
        prefix.update(&[u8::from(complete)]);
        for name in &names {
            prefix.update(&(name.len() as u64).to_le_bytes());
            prefix.update(name.as_bytes());
        }
        let mut seeking = resume.is_some();
        for path in names {
            if start.elapsed() > Duration::from_secs(10) {
                return Err(Fault::Limit);
            }
            if glob.as_ref().is_some_and(|g| !g.is_match(&path)) {
                continue;
            }
            let at = resume.as_ref().filter(|(p, ..)| p == &path);
            let expected = file.as_ref().map(|s| s.revision.as_str());
            let source = match self.source(&path, expected) {
                Ok(source) => source,
                Err(e @ (Fault::Limit | Fault::Unsupported)) if file.is_none() && at.is_none() => {
                    let reason = if e == Fault::Limit {
                        Partial::SourceLimit
                    } else {
                        Partial::UnsupportedSource
                    };
                    if !page.partial.contains(&reason) {
                        page.partial.push(reason);
                    }
                    prefix.update(&[0]);
                    page.complete = false;
                    continue;
                }
                Err(e) => return Err(e),
            };
            prefix.update(&[1]);
            prefix.update(source.revision.as_bytes());
            if seeking {
                let Some((_, digest, _)) = at else { continue };
                if prefix.finalize().as_bytes() != digest {
                    return Err(Fault::Stale);
                }
                seeking = false;
            }
            let mut line = 1;
            let mut previous = 0;
            let hits = source
                .text
                .match_indices(query.unwrap_or(""))
                .take(if query.is_some() { usize::MAX } else { 1 });
            for (offset, hit) in hits {
                if at.is_some_and(|(_, _, n)| offset < *n) {
                    continue;
                }
                if page.items.len() == 32 {
                    let token = self.token();
                    self.ledger.refs.insert(
                        token.clone(),
                        Reference::Search {
                            key: key.into(),
                            path,
                            digest: *prefix.finalize().as_bytes(),
                            offset,
                        },
                    );
                    page.complete = false;
                    page.partial.push(Partial::PageLimit);
                    page.next = Some(token);
                    return Ok((page, *prefix.finalize().as_bytes()));
                }
                line += source.text[previous..offset]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count();
                previous = offset;
                let span = Span {
                    handle: self.token(),
                    path: path.clone(),
                    revision: source.revision.clone(),
                    line,
                    start: offset,
                    end: offset + hit.len(),
                };
                self.ledger
                    .refs
                    .insert(span.handle.clone(), Reference::File(span.clone()));
                page.items.push(span)
            }
        }
        if seeking {
            return Err(Fault::Stale);
        }
        Ok((page, *prefix.finalize().as_bytes()))
    }

    fn read(&mut self, request: Read, mut span: Span, continued: bool) -> Result<Page, Fault> {
        #[cfg(all(test, target_os = "linux", feature = "guest"))]
        crate::driver::guest_tests::trace_read(&span.path, false);
        let source = self.source(&span.path, Some(&span.revision))?;
        #[cfg(all(test, target_os = "linux", feature = "guest"))]
        crate::driver::guest_tests::trace_read(&span.path, true);
        let text = &source.text;
        if !continued {
            span.line = request.line.unwrap_or(span.line);
            span.start = if span.line == 1 {
                0
            } else {
                text.match_indices('\n')
                    .nth(span.line - 2)
                    .map(|(i, _)| i + 1)
                    .filter(|i| *i < text.len())
                    .ok_or(Fault::Denied)?
            };
        }
        let lines = &text[span.start..];
        let bytes = if self.model_pages {
            model_read_len(lines, request.count)?
        } else {
            lines
                .split_inclusive('\n')
                .take(request.count)
                .map(str::len)
                .sum::<usize>()
        };
        span.end = span.start + bytes.min(8192);
        while !text.is_char_boundary(span.end) {
            span.end -= 1;
        }
        span.handle = self.token();
        self.ledger
            .refs
            .insert(span.handle.clone(), Reference::File(span.clone()));
        let body = &text[span.start..span.end];
        let mut next = None;
        if span.end < text.len() {
            let mut tail = span.clone();
            tail.start = span.end;
            tail.line += body.bytes().filter(|b| *b == b'\n').count();
            tail.handle = self.token();
            next = Some(tail.handle.clone());
            self.ledger
                .refs
                .insert(tail.handle.clone(), Reference::Offset(tail));
        }
        Ok(Page {
            items: vec![span],
            text: Some(body.to_owned()),
            complete: next.is_none(),
            partial: if next.is_none() {
                vec![]
            } else {
                vec![Partial::PageLimit]
            },
            next,
        })
    }
}

type Lane = (usize, Result<Page, Fault>, usize, Ledger);

impl Inspector {
    fn lanes(&mut self, requests: [Prepared; 2], mut accept: impl FnMut(&mut Self, Lane)) {
        // Disjoint byte allowances prevent concurrent scans overspending the turn.
        // Neither worker mutates the parent's handles or publishes a page.
        let budget = self.ledger.remaining;
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        std::thread::scope(|scope| {
            for (index, request) in requests.into_iter().enumerate() {
                let allowance = budget / 2 + if index == 0 { budget % 2 } else { 0 };
                let mut lane = self.isolated(allowance);
                let sender = tx.clone();
                let spawn = std::thread::Builder::new().spawn_scoped(scope, move || {
                    // Only the byte debit survives a failed isolated read.
                    // Settle it here so an unwind cannot discard its sibling.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        lane.run(request)
                    }))
                    .unwrap_or(Err(Fault::Unsupported));
                    let _ = sender.send((
                        index,
                        result,
                        allowance - lane.ledger.remaining,
                        lane.ledger,
                    ));
                });
                if spawn.is_err() {
                    let _ = tx.send((index, Err(Fault::Unsupported), 0, Ledger::default()));
                }
            }

            drop(tx);
            for outcome in rx {
                accept(self, outcome);
            }
        });
    }

    pub(crate) fn direct_reads(
        &mut self,
        requests: [(&str, &str); 2],
        first: impl FnOnce(usize, Page, Ledger),
    ) -> Result<(usize, Page), Fault> {
        let [left, right] = requests.map(|(_, raw)| self.ledger.prepare("read", raw));
        if !self.ledger.can_pair() {
            return Err(Fault::Limit);
        }
        let mut earlier = Some(first);
        let mut last = Err(Fault::Unsupported);
        self.lanes([left?, right?], |parent, (index, result, spent, lane)| {
            parent.ledger.remaining -= spent;
            parent.ledger.calls += 1;
            match result {
                Ok(page) => {
                    let [Proof::Read(digest)] = lane.pages.as_slice() else {
                        last = Err(Fault::Denied);
                        return;
                    };
                    parent.ledger.refs.extend(lane.refs);
                    parent.ledger.pages.push(Proof::PairedRead {
                        page: *digest,
                        request: read_key(requests[index]),
                    });
                    if let Some(send) = earlier.take() {
                        send(index, page, parent.ledger());
                    } else {
                        last = Ok((index, page));
                    }
                }
                Err(fault) => last = Err(fault),
            }
        });
        last
    }
}

impl Ledger {
    fn has_read(&self, digest: [u8; 32]) -> bool {
        self.pages.iter().any(|proof| matches!(proof, Proof::Read(saved) | Proof::PairedRead { page: saved, .. } if *saved == digest))
    }

    pub(crate) fn proves_read(
        &self,
        previous: &Self,
        (id, arguments): (&str, &str),
        page: &Page,
    ) -> bool {
        let Ok(Prepared::Read { span, request, .. }) = previous.prepare("read", arguments) else {
            return false;
        };
        let [issued] = page.items.as_slice() else {
            return false;
        };
        let Some((
            Proof::PairedRead {
                page: digest,
                request: key,
            },
            prefix,
        )) = self.pages.split_last()
        else {
            return false;
        };
        prefix == previous.pages
            && *key == read_key((id, arguments))
            && page_digest(page).as_ref() == Ok(digest)
            && issued.path == span.path
            && issued.revision == span.revision
            && issued.line == request.line.unwrap_or(span.line)
            && matches!(self.refs.get(&issued.handle), Some(Reference::File(saved)) if saved == issued)
    }

    pub(crate) fn can_pair(&self) -> bool {
        #[cfg(feature = "guest")]
        if self.has_reservation() {
            return false;
        }
        // Leave each lane enough for the largest permitted local file.
        self.calls <= CALLS - 2 && self.remaining >= 2 * super::workspace::MAX_FILE
    }

    #[cfg(feature = "guest")]
    pub(crate) fn has_reservation(&self) -> bool {
        self.reserved_lane.is_some()
    }

    pub(crate) fn costs(&self) -> (usize, usize) {
        (self.calls, BYTES - self.remaining)
    }

    // Only lanes without a receipt need a debit. A retry pays for a new dispatch.
    pub(crate) fn hold_read(
        &mut self,
        calls: usize,
        bytes: usize,
        pair: bool,
    ) -> Result<(), Fault> {
        #[cfg(feature = "guest")]
        if self.has_reservation() {
            return Err(Fault::Denied);
        }
        let remaining = BYTES.checked_sub(bytes).ok_or(Fault::Limit)?;
        if calls > CALLS
            || !(self.calls.checked_add(1) == Some(calls)
                || (pair && self.can_pair() && self.calls + 2 == calls))
            || self.remaining > BYTES
            || remaining > self.remaining
        {
            return Err(Fault::Denied);
        }
        self.calls = calls;
        self.remaining = remaining;
        Ok(())
    }

    // Apply only costs. Uncommitted handles and proofs belong to the
    // drained worker's later VM state and cannot accompany this frame.
    #[cfg(feature = "guest")]
    pub(crate) fn hold_guest(
        &mut self,
        waiting: &[(&str, &str)],
        calls: usize,
        bytes: usize,
    ) -> Result<(), Fault> {
        let remaining = BYTES.checked_sub(bytes).ok_or(Fault::Limit)?;
        if calls > CALLS
            || self.remaining > BYTES
            || remaining > self.remaining
            || self.costs() == (calls, bytes)
        {
            return Err(Fault::Denied);
        }
        if calls != self.calls {
            // A dispatch prepays the whole waiting set exactly once. If
            // only revalidation ran, leave the prior reservation untouched.
            if self.has_reservation() || self.calls.checked_add(waiting.len()) != Some(calls) {
                return Err(Fault::Denied);
            }
            self.reserved_lane = Some(reservation_key(waiting).ok_or(Fault::Denied)?);
        }
        self.calls = calls;
        self.remaining = remaining;
        Ok(())
    }
}

#[cfg(feature = "guest")]
type Settlement = (usize, Result<Page, Fault>, Ledger);

#[cfg(feature = "guest")]
fn lane_key(call: (&str, &str)) -> [u8; 32] {
    operation_key("kaji guest paired operation v1", call)
}

fn read_key(request: (&str, &str)) -> [u8; 32] {
    operation_key("kaji direct read slot v1", request)
}

fn operation_key(domain: &str, (name, raw): (&str, &str)) -> [u8; 32] {
    let mut digest = blake3::Hasher::new_derive_key(domain);
    digest.update(&(name.len() as u64).to_le_bytes());
    digest.update(name.as_bytes());
    digest.update(raw.as_bytes());
    *digest.finalize().as_bytes()
}

#[cfg(feature = "guest")]
fn pair_key(calls: [(&str, &str); 2]) -> [u8; 32] {
    let mut digest = blake3::Hasher::new_derive_key("kaji guest pending pair v1");
    for call in calls {
        digest.update(&lane_key(call));
    }
    *digest.finalize().as_bytes()
}

#[cfg(feature = "guest")]
fn reservation_key(calls: &[(&str, &str)]) -> Option<[u8; 32]> {
    match calls {
        [one] => Some(lane_key(*one)),
        [left, right] => Some(pair_key([*left, *right])),
        _ => None,
    }
}

#[cfg(feature = "guest")]
impl Inspector {
    pub(crate) fn has_reservation(&self) -> bool {
        self.ledger.has_reservation()
    }

    pub(crate) fn remaining_calls(&self) -> u32 {
        (CALLS - self.calls()) as u32
    }

    pub(crate) fn matches_reservation(&self, calls: &[(&str, &str)]) -> bool {
        let Some(key) = reservation_key(calls) else {
            return false;
        };
        self.ledger.reserved_lane == Some(key)
            && self.ledger.calls >= self.ledger.pages.len() + calls.len()
            && match calls {
                [("duplicates", raw)] => crate::inspector::argument(raw).is_some(),
                _ => calls
                    .iter()
                    .all(|(name, raw)| self.ledger.validate(name, raw).is_ok()),
            }
    }

    pub(crate) fn guest_duplicates(
        &mut self,
        raw: &str,
    ) -> Result<crate::inspector::Duplicates, Fault> {
        let call = ("duplicates", raw);
        if self.has_reservation() {
            if !self.matches_reservation(&[call]) {
                return Err(Fault::Denied);
            }
        } else {
            self.charge_call()?;
        }
        let result = self.read_duplicates(raw);
        // Cancellation leaves the same intent waiting in the saved frame.
        self.ledger.reserved_lane = matches!(result, Err(Fault::Cancelled)).then(|| lane_key(call));
        result
    }

    pub(crate) fn guest_call(&mut self, name: &str, raw: &str) -> Result<Page, Fault> {
        let result = if self.has_reservation() {
            self.resume_lane(name, raw)
        } else {
            self.execute(name, raw)
        };
        if matches!(result, Err(Fault::Cancelled)) && self.cancelled() {
            self.ledger.reserved_lane = Some(lane_key((name, raw)));
        }
        result
    }

    fn resume_lane(&mut self, name: &str, raw: &str) -> Result<Page, Fault> {
        if self.ledger.reserved_lane != Some(lane_key((name, raw))) {
            return Err(Fault::Denied);
        }
        let request = self.ledger.prepare(name, raw)?;
        self.ledger.reserved_lane = None;
        self.dispatch(request)
    }

    pub(crate) fn pair(&mut self, calls: [(&str, &str); 2]) -> Result<Vec<Settlement>, Fault> {
        if self.has_reservation() {
            if !self.matches_reservation(&calls) {
                return Err(Fault::Denied);
            }
        } else {
            if self.ledger.calls > CALLS - 2 {
                return Err(Fault::Limit);
            }
            self.ledger.calls += 2;
        }
        let [left, right] = calls.map(|(name, raw)| self.ledger.prepare(name, raw));
        let requests = [left?, right?];
        let keys = calls.map(lane_key);
        let mut outcomes = Vec::with_capacity(2);
        self.lanes(requests, |_, lane| outcomes.push(lane));
        #[cfg(all(test, target_os = "linux"))]
        let outcomes = crate::driver::guest_tests::order(outcomes);
        // Both workers have already spent their physical bytes at this point,
        // even if only the first settlement survives a subsequent process exit.
        for (_, _, used, _) in &outcomes {
            self.ledger.remaining -= used;
        }
        let mut settled = Vec::with_capacity(2);
        for (index, result, _, lane) in outcomes {
            // An owner stop interrupts an attempt. Only terminal tool results
            // settle slots, including faults that raced the stop.
            if matches!(result, Err(Fault::Cancelled)) && self.cancelled() {
                continue;
            }
            if result.is_ok() {
                self.ledger.refs.extend(lane.refs);
                self.ledger.pages.extend(lane.pages);
            }
            self.ledger.reserved_lane = settled.is_empty().then_some(keys[1 - index]);
            settled.push((index, result, self.ledger()));
        }
        if settled.is_empty() {
            self.ledger.reserved_lane = Some(pair_key(calls));
        }
        Ok(settled)
    }
}

#[cfg(test)]
mod tests;
