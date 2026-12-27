//! Register instructions for the release A profile. Destinations come first.
//! Conditional targets are absolute and name the unsuccessful edge.
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub(crate) type Reg = usize;
pub(crate) const FIND_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Tag {
    Ok,
    Err,
    Some,
    None,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Literal {
    Bool(bool),
    Int(u64),
    Text(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Request {
    Find(Reg),
    Grep(Reg),
    Lookup(Reg),
    GrepIn(Reg, Reg),
    LookupIn(Reg, Reg),
    Read(Reg, Reg),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Op {
    Text(Reg, String),
    Int(Reg, u64),
    Bool(Reg, bool),
    Unit(Reg),
    Move(Reg, Reg),
    Copy(Reg, Reg),
    Drop(Reg),
    Array(Reg, Vec<Reg>),
    Pair(Reg, Reg, Reg),
    Split(Reg, Reg, Reg),
    Equal(Reg, Reg, Reg, bool),
    Jump(usize),
    Unless(Reg, usize),
    Next(Reg, Reg, usize),
    Try(Reg, Reg),
    Wrap(Reg, Tag, Option<Reg>),
    Test(Reg, Vec<Tag>, Option<Literal>, usize),
    Unwrap(Reg, Reg, Tag, usize),
    Call(Reg, Vec<Request>),
    Collector(Reg, usize),
    Push(Reg, Reg),
    Return(Reg),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cost {
    pub(crate) children: usize,
    pub(crate) parallel: usize,
    pub(crate) pushes: usize,
    pub(crate) page_bytes: usize,
    pub(crate) fuel: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Image {
    pub(crate) source: String,
    digest: [u8; 32],
    pub(super) must_handle: Vec<bool>,
    pub(crate) code: Vec<Op>,
    pub(crate) origins: Vec<Range<usize>>,
    pub(crate) cost: Cost,
}

impl Image {
    pub(super) fn seal(
        source: &str,
        must_handle: Vec<bool>,
        code: Vec<Op>,
        origins: Vec<Range<usize>>,
        cost: Cost,
    ) -> Option<Self> {
        let mut image = Self {
            source: source.to_owned(),
            digest: [0; 32],
            must_handle,
            code,
            origins,
            cost,
        };
        image.digest = image.checksum()?;
        Some(image)
    }

    // Changing the compiler or catalog invalidates a pending image. The
    // journal and VM frame independently bind the complete serialized image.
    fn checksum(&self) -> Option<[u8; 32]> {
        let mut hash = blake3::Hasher::new_derive_key("kaji-rust/1 release-A compiler 1 image 1");
        serde_json::to_writer(
            &mut hash,
            &(
                crate::actions::VERSION,
                crate::actions::CATALOG,
                &self.source,
                &self.must_handle,
                &self.code,
                &self.origins,
                self.cost,
            ),
        )
        .ok()?;
        Some(*hash.finalize().as_bytes())
    }

    /// Validate the allocated code, including untaken paths, before replay.
    pub(crate) fn verify(&self) -> bool {
        let n = self.must_handle.len();
        let cost = self.cost;
        (1..=8192).contains(&self.source.len())
            && (1..=1024).contains(&n)
            && (1..=4096).contains(&self.code.len())
            && matches!(self.code.last(), Some(Op::Return(_)))
            && self.origins.len() == self.code.len()
            && self
                .origins
                .iter()
                .all(|span| self.source.get(span.clone()).is_some())
            && (1..=100_000).contains(&cost.fuel)
            && cost.children <= 32
            && cost.parallel <= cost.children.min(2)
            && cost.pushes <= 32
            && cost.page_bytes <= cost.children * 8192
            && self
                .code
                .iter()
                .enumerate()
                .all(|(pc, op)| op.valid(pc, &self.code, n))
            && self.checksum() == Some(self.digest)
            && ownership(&self.code, &self.must_handle).is_ok()
    }
}

impl Op {
    fn valid(&self, pc: usize, code: &[Self], n: usize) -> bool {
        use Op::*;
        let forward = |target| pc < target && target < code.len();
        match *self {
            Text(d, ref s) => d < n && s.len() <= 8192,
            Int(d, v) => d < n && (1..=65535).contains(&v),
            Bool(d, _) | Unit(d) | Drop(d) | Return(d) => d < n,
            Move(d, r) | Copy(d, r) | Try(d, r) | Push(d, r) => d < n && r < n,
            Array(d, ref regs) => {
                d < n && (1..=32).contains(&regs.len()) && regs.iter().all(|&r| r < n)
            }
            Pair(d, a, b) | Split(d, a, b) | Equal(d, a, b, _) => d < n && a < n && b < n,
            Jump(t) => forward(t) || (t < pc && matches!(code[t], Next(..))),
            Unless(r, t) => r < n && forward(t),
            Next(d, r, t) => d < n && r < n && forward(t),
            Wrap(d, tag, r) => {
                d < n && (tag == Tag::None) == r.is_none() && r.is_none_or(|r| r < n)
            }
            Test(r, ref tags, ref literal, t) => {
                r < n
                    && forward(t)
                    && tags.len() <= 32
                    && match literal {
                        Some(Literal::Int(v)) => (1..=65535).contains(v),
                        Some(Literal::Text(v)) => v.len() <= 8192,
                        _ => true,
                    }
            }
            Unwrap(d, r, tag, t) => d < n && r < n && tag != Tag::None && t == pc,
            Call(d, ref requests) => {
                d < n
                    && (1..=2).contains(&requests.len())
                    && requests.iter().all(|req| match *req {
                        Request::Find(a) | Request::Grep(a) | Request::Lookup(a) => a < n,
                        Request::GrepIn(a, b) | Request::LookupIn(a, b) | Request::Read(a, b) => {
                            a < n && b < n
                        }
                    })
            }
            Collector(d, cap) => d < n && (1..=32).contains(&cap),
        }
    }
}

impl Cost {
    pub(super) fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            children: self.children.checked_add(other.children)?,
            parallel: self.parallel.max(other.parallel),
            pushes: self.pushes.checked_add(other.pushes)?,
            page_bytes: self.page_bytes.checked_add(other.page_bytes)?,
            fuel: self.fuel.checked_add(other.fuel)?,
        })
    }

    pub(super) fn repeat(self, n: usize) -> Option<Self> {
        Some(Self {
            children: self.children.checked_mul(n)?,
            parallel: self.parallel,
            pushes: self.pushes.checked_mul(n)?,
            page_bytes: self.page_bytes.checked_mul(n)?,
            fuel: self.fuel.checked_mul(n)?,
        })
    }

    pub(super) fn choice(self, other: Self) -> Self {
        Self {
            children: self.children.max(other.children),
            parallel: self.parallel.max(other.parallel),
            pushes: self.pushes.max(other.pushes),
            page_bytes: self.page_bytes.max(other.page_bytes),
            fuel: self.fuel.max(other.fuel),
        }
    }
}

mod verify;
pub(super) use verify::ownership;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_checks_allocated_code_even_with_a_matching_digest() {
        let image = crate::guest::check::compile("{ Ok(1) }").unwrap();
        for invalid in [
            Op::Int(0, 0),
            Op::Move(0, 0),
            Op::Int(image.must_handle.len(), 1),
            Op::Jump(image.code.len()),
            Op::Call(0, vec![]),
        ] {
            let mut copy = image.clone();
            copy.code[0] = invalid;
            copy.digest = copy.checksum().unwrap();
            assert!(!copy.verify());
        }
    }
}
