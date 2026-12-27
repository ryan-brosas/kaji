use super::{
    Action, Fault, Page, Partial, Read, Span,
    workspace::{Local, Source},
};
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const BYTES: usize = 16 * 1024 * 1024;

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

#[derive(Clone)]
enum Reference {
    File(Span),
    Offset(Span),
    Search {
        key: String,
        path: String,
        digest: blake3::Hash,
        offset: usize,
    },
}

/// A synchronous, single-turn catalog. Run filesystem operations on a blocking worker.
pub struct Inspector {
    files: Box<dyn Files>,
    cancel: CancellationToken,
    scope: RandomState,
    refs: HashMap<String, Reference>,
    calls: usize,
    remaining: usize,
}
impl Inspector {
    pub fn open(root: &Path, allowed: Vec<String>) -> Result<Self, Fault> {
        Ok(Self::new(Box::new(Local::open(root, allowed)?)))
    }
    pub(super) fn new(files: Box<dyn Files>) -> Self {
        Self {
            files,
            cancel: CancellationToken::new(),
            scope: RandomState::new(),
            refs: HashMap::new(),
            calls: 0,
            remaining: BYTES,
        }
    }
    pub fn calls(&self) -> usize {
        self.calls
    }
    pub fn bytes_read(&self) -> usize {
        BYTES - self.remaining
    }
    pub fn cancellation(&self) -> impl Fn() + Send + Sync + use<> {
        let cancel = self.cancel.clone();
        move || cancel.cancel()
    }
    fn token(&self) -> String {
        format!("r{:016x}", self.scope.hash_one(self.refs.len()))
    }
    fn source(&mut self, path: &str, expected: Option<&str>) -> Result<Source, Fault> {
        let source = self.files.source(path, &mut self.remaining, &self.cancel)?;
        if expected.is_some_and(|r| r != source.revision) {
            return Err(Fault::Stale);
        }
        Ok(source)
    }

    pub fn execute(&mut self, name: &str, raw: &str) -> Result<Page, Fault> {
        if self.calls >= 32 {
            return Err(Fault::Limit);
        }
        self.calls += 1;
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        let start = Instant::now();
        let result = match Action::parse(name, raw)? {
            Action::Read(a) => self.read(a),
            Action::Find(a) => {
                let glob = globset::GlobBuilder::new(&a.glob)
                    .literal_separator(true)
                    .build()
                    .map_err(|_| Fault::Denied)?
                    .compile_matcher();
                self.scan(
                    Some(glob),
                    None,
                    None,
                    &format!("find:{}", a.glob),
                    a.after,
                    start,
                )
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
                self.scan(None, Some(&a.query), file, &key, a.after, start)
            }
        }?;
        if self.cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err(Fault::Limit);
        }
        Ok(result)
    }

    fn scan(
        &mut self,
        glob: Option<globset::GlobMatcher>,
        query: Option<&str>,
        file: Option<Span>,
        key: &str,
        after: Option<String>,
        start: Instant,
    ) -> Result<Page, Fault> {
        let resume = match after {
            Some(handle) => match self.refs.get(&handle) {
                Some(Reference::Search {
                    key: original,
                    path,
                    digest,
                    offset,
                }) if original == key => Some((path.clone(), *digest, *offset)),
                _ => return Err(Fault::Denied),
            },
            None => None,
        };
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
                if prefix.finalize() != *digest {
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
                    self.refs.insert(
                        token.clone(),
                        Reference::Search {
                            key: key.into(),
                            path,
                            digest: prefix.finalize(),
                            offset,
                        },
                    );
                    page.complete = false;
                    page.partial.push(Partial::PageLimit);
                    page.next = Some(token);
                    return Ok(page);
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
                self.refs
                    .insert(span.handle.clone(), Reference::File(span.clone()));
                page.items.push(span)
            }
        }
        if seeking {
            return Err(Fault::Stale);
        }
        Ok(page)
    }

    fn read(&mut self, request: Read) -> Result<Page, Fault> {
        let (mut span, continued) = match self.refs.get(&request.handle) {
            Some(Reference::File(s)) => (s.clone(), false),
            Some(Reference::Offset(s)) if request.line.is_none() => (s.clone(), true),
            _ => return Err(Fault::Denied),
        };
        let source = self.source(&span.path, Some(&span.revision))?;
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
        let bytes = lines
            .split_inclusive('\n')
            .take(request.count)
            .map(str::len)
            .sum::<usize>();
        span.end = span.start + bytes.min(8192);
        while !text.is_char_boundary(span.end) {
            span.end -= 1;
        }
        span.handle = self.token();
        self.refs
            .insert(span.handle.clone(), Reference::File(span.clone()));
        let body = &text[span.start..span.end];
        let mut next = None;
        if span.end < text.len() {
            let mut tail = span.clone();
            tail.start = span.end;
            tail.line += body.bytes().filter(|b| *b == b'\n').count();
            tail.handle = self.token();
            next = Some(tail.handle.clone());
            self.refs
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
