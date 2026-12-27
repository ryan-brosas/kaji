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
    pub(crate) digest: String,
    pub(crate) registers: usize,
    pub(crate) code: Vec<Op>,
    pub(crate) origins: Vec<Range<usize>>,
    pub(crate) cost: Cost,
}

impl Image {
    /// Reconstruct the canonical image and compare every field, including
    /// operands, origins and charges, before using an untrusted saved image.
    pub(crate) fn verify(&self) -> bool {
        super::check::compile(&self.source).is_ok_and(|fresh| fresh == *self)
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
