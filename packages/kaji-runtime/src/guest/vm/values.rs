use super::{Check, Intent, StoredReceipt, Success, Tag, Vm};
use crate::actions::{self, Page, Span};
use crate::guest::ir::{HANDLE_LIST_LIMIT, Literal, Request, Transform};
use crate::inspector::Duplicates;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Value {
    Text(String),
    Int(u64),
    Bool(bool),
    Unit,
    Handle(Span),
    Page(Page),
    Duplicates(Duplicates),
    Pair(Box<(Value, Value)>),
    Record(Vec<(String, Value)>),
    Tagged(Tag, Option<Box<Value>>),
    List(VecDeque<Value>),
    Collector(usize, VecDeque<Value>),
    // A shared lookup may cross an interpreter quantum. Keep only the
    // metadata needed by shared reads, never a pointer or a second handle.
    HitLine(usize),
    TextLength(usize),
}

impl Value {
    pub(super) fn wrap(tag: Tag, item: Value) -> Self {
        Self::Tagged(tag, Some(Box::new(item)))
    }
    pub(super) fn copied(&self) -> Check<Self> {
        match self {
            Self::Bool(_) | Self::Int(_) => Ok(self.clone()),
            _ => Err("invalid_copy"),
        }
    }
    pub(super) fn peek(&self) -> Check<Self> {
        match self {
            Self::Handle(hit) => Ok(Self::HitLine(hit.line)),
            Self::Text(text) => Ok(Self::TextLength(text.len())),
            _ => self.copied(),
        }
    }
    pub(super) fn text(self) -> Check<String> {
        match self {
            Self::Text(text) => Ok(text),
            _ => Err("expected_text"),
        }
    }
    fn handle(self) -> Check<String> {
        match self {
            Self::Handle(span) => Ok(span.handle),
            _ => Err("expected_handle"),
        }
    }
    fn items(&mut self) -> Check<&mut VecDeque<Value>> {
        match self {
            Self::List(items) | Self::Collector(_, items) => Ok(items),
            _ => Err("expected_iterator"),
        }
    }

    pub(super) fn next(&mut self) -> Check<Option<Value>> {
        Ok(self.items()?.pop_front())
    }

    // Reorder or shrink the owned queue before the first loop iteration.
    // No iterator or borrowed handle needs to survive an await.
    pub(super) fn transform(&mut self, op: Transform, fuel: &mut usize) -> Check<()> {
        let items = self.items()?;
        *fuel = fuel.checked_sub(items.len()).ok_or("fuel_exhausted")?;
        match op {
            Transform::Skip(n) => {
                items.drain(..n.min(items.len()));
            }
            Transform::Take(n) => items.truncate(n),
            Transform::Reverse => items.make_contiguous().reverse(),
        }
        Ok(())
    }
    pub(super) fn matches(&self, tags: &[Tag], literal: Option<&Literal>) -> bool {
        let mut item = Some(self);
        for tag in tags {
            let Some(Self::Tagged(actual, inner)) = item else {
                return false;
            };
            if actual != tag {
                return false;
            }
            item = inner.as_deref();
        }
        match (literal, item) {
            (None, _) => true,
            (Some(Literal::Bool(a)), Some(Self::Bool(b))) => a == b,
            (Some(Literal::Int(a)), Some(Self::Int(b))) => a == b,
            (Some(Literal::Text(a)), Some(Self::Text(b))) => a == b,
            _ => false,
        }
    }

    pub(super) fn output(self, returned_report: &mut bool) -> Check<Json> {
        Ok(match self {
            Self::HitLine(_) | Self::TextLength(_) => return Err("invalid_output"),
            Self::Text(text) => Json::String(text),
            Self::Int(n) => n.into(),
            Self::Bool(b) => b.into(),
            Self::Unit | Self::Tagged(Tag::None, None) => Json::Null,
            Self::Tagged(Tag::Some, Some(v)) => v.output(returned_report)?,
            Self::Tagged(Tag::Ok, Some(v)) => json!({"Ok":v.output(returned_report)?}),
            Self::Tagged(Tag::Err, Some(v)) => json!({"Err":v.output(returned_report)?}),
            Self::Tagged(Tag::Variant(name), Some(v)) => json!({name:v.output(returned_report)?}),
            Self::Tagged(Tag::UnitVariant(name), None) => Json::String(name),
            Self::Record(fields) => Json::Object(
                fields
                    .into_iter()
                    .map(|(name, value)| Ok((name, value.output(returned_report)?)))
                    .collect::<Check<_>>()?,
            ),
            Self::Tagged(..) => return Err("invalid_tag"),
            Self::List(items) | Self::Collector(_, items) => Json::Array(
                items
                    .into_iter()
                    .map(|item| item.output(returned_report))
                    .collect::<Check<_>>()?,
            ),
            Self::Page(page) => serde_json::to_value(page).map_err(|_| "invalid_page")?,
            Self::Duplicates(report) => {
                *returned_report = true;
                serde_json::to_value(report).map_err(|_| "invalid_receipt")?
            }
            Self::Handle(span) => serde_json::to_value(span).map_err(|_| "invalid_span")?,
            Self::Pair(pair) => Json::Array(vec![
                pair.0.output(returned_report)?,
                pair.1.output(returned_report)?,
            ]),
        })
    }

    pub(super) fn project(request: &Request, receipt: &StoredReceipt) -> Self {
        let result = match receipt {
            Err(code) => Err(code.as_str()),
            Ok(Success::Page(page)) if !matches!(request, Request::Duplicates(_)) => {
                Self::from_page(request, page)
            }
            Ok(Success::Duplicates(report)) if matches!(request, Request::Duplicates(_)) => {
                Ok(Self::Duplicates(report.clone()))
            }
            Ok(_) => Err("invalid_receipt"),
        };
        match result {
            Ok(value) => Self::wrap(Tag::Ok, value),
            Err(code) => Self::wrap(Tag::Err, Self::Text(code.to_owned())),
        }
    }

    fn from_page(request: &Request, page: &Page) -> Check<Self> {
        if matches!(
            request,
            Request::Read(..) | Request::ReadAt(..) | Request::ReadNext(..)
        ) {
            if page.text.is_none() || page.items.len() != 1 {
                return Err("invalid_read");
            }
            return Ok(Self::Page(page.clone()));
        }
        if !page.complete || !page.partial.is_empty() || page.next.is_some() {
            return Err("incomplete_search");
        }
        if let Request::Ls(dir) = request {
            if page.items.len() > 32 || page.text.is_some() {
                return Err("invalid_listing");
            }
            let mut entries = BTreeSet::new();
            for file in &page.items {
                let relative = if dir == "." {
                    file.path.as_str()
                } else {
                    file.path
                        .strip_prefix(dir)
                        .and_then(|s| s.strip_prefix('/'))
                        .ok_or("invalid_listing")?
                };
                if relative.split('/').any(|s| matches!(s, "" | "." | ".."))
                    || relative.chars().any(char::is_control)
                {
                    return Err("invalid_listing");
                }
                let name = relative
                    .split_inclusive('/')
                    .next()
                    .ok_or("invalid_listing")?;
                entries.insert(name);
            }
            return Ok(Self::List(
                entries
                    .into_iter()
                    .map(|name| Self::Text(name.into()))
                    .collect(),
            ));
        }
        if let Request::File(path) = request {
            return match page.items.as_slice() {
                [] => Err("missing_file"),
                [file] if page.text.is_none() && &file.path == path => {
                    Ok(Self::Handle(file.clone()))
                }
                [_] => Err("invalid_file"),
                _ => Err("ambiguous_file"),
            };
        }
        let list = match *request {
            Request::Find(_) => Some((HANDLE_LIST_LIMIT, "find_limit")),
            Request::FindBounded(_, limit) => Some((limit, "find_limit")),
            Request::GrepAll(_) | Request::GrepAllIn(..) => {
                Some((HANDLE_LIST_LIMIT, "match_limit"))
            }
            _ => None,
        };
        if let Some((limit, error)) = list {
            if page.items.len() > limit {
                return Err(error);
            }
            return Ok(Self::List(
                page.items.iter().cloned().map(Self::Handle).collect(),
            ));
        }
        let lookup = matches!(request, Request::Lookup(_) | Request::LookupIn(..));
        match page.items.as_slice() {
            [] if lookup => Ok(Self::Tagged(Tag::None, None)),
            [] => Err("missing_hit"),
            [hit] if lookup => Ok(Self::wrap(Tag::Some, Self::Handle(hit.clone()))),
            [hit] => Ok(Self::Handle(hit.clone())),
            _ => Err("ambiguous_hit"),
        }
    }
}

impl Vm {
    pub(super) fn intent(&mut self, ordinal: u32, request: &Request) -> Check<Option<Intent>> {
        let (name, args) = match *request {
            Request::Duplicates(ref trace) => ("duplicates", json!({"trace":trace})),
            Request::File(ref path) => ("find", json!({"glob":path})),
            Request::Ls(ref path) => {
                let glob = if path == "." {
                    "**".to_owned()
                } else {
                    format!("{path}/**")
                };
                ("find", json!({"glob":glob}))
            }
            Request::Find(glob) | Request::FindBounded(glob, _) => {
                ("find", json!({"glob":self.take(glob)?.text()?}))
            }
            Request::Grep(q) | Request::GrepAll(q) | Request::Lookup(q) => {
                ("grep", json!({"query":self.take(q)?.text()?}))
            }
            Request::GrepIn(file, q) | Request::GrepAllIn(file, q) | Request::LookupIn(file, q) => {
                (
                    "grep",
                    json!({"file":self.take(file)?.handle()?,"query":self.take(q)?.text()?}),
                )
            }
            Request::Read(reference, count)
            | Request::ReadAt(reference, _, count)
            | Request::ReadNext(reference, count) => {
                let input = self.take(reference)?;
                let Value::Int(count) = self.take(count)? else {
                    return Err("expected_count");
                };
                let handle = if matches!(request, Request::ReadNext(..)) {
                    let Value::Page(page) = input else {
                        return Err("expected_page");
                    };
                    let Some(offset) = page.next else {
                        return Ok(None);
                    };
                    offset
                } else {
                    input.handle()?
                };
                let mut args = json!({"handle":handle,"count":count});
                if let Request::ReadAt(_, line, _) = *request {
                    let Value::Int(line) = self.take(line)? else {
                        return Err("expected_line");
                    };
                    args["line"] = line.into();
                }
                ("read", args)
            }
        };
        let arguments = args.to_string();
        if !actions::valid(name, &arguments) {
            return Err("denied_action");
        }
        Ok(Some(Intent {
            ordinal,
            name: name.to_owned(),
            arguments,
        }))
    }
}
