//! Register instructions shared by the versioned guest profiles. Destinations come first.
//! Conditional targets are absolute and name the unsuccessful edge.
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub(crate) type Reg = usize;
pub(super) const MAX_REGISTERS: usize = 1024;
pub(crate) const HANDLE_LIST_LIMIT: usize = 8;
pub const IMPORT_LIST_LIMIT: usize = 8;
pub(super) const MAX_OWNED: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum PageField {
    Complete,
    Line,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Relation {
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Tag {
    Ok,
    Err,
    Some,
    None,
    Variant(String),
    UnitVariant(String),
}

impl Tag {
    pub(super) fn unit(&self) -> bool {
        matches!(self, Self::None | Self::UnitVariant(_))
    }

    fn valid(&self, profile: Profile) -> bool {
        match self {
            Self::Variant(name) | Self::UnitVariant(name) => profile.named() && valid_label(name),
            _ => true,
        }
    }
}

pub(super) fn valid_label(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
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
    GrepAll(Reg),
    GrepAllIn(Reg, Reg),
    Lookup(Reg),
    GrepIn(Reg, Reg),
    LookupIn(Reg, Reg),
    Read(Reg, Reg),
    File(String),
    Ls(String),
    ReadAt(Reg, Reg, Reg),
    ReadNext(Reg, Reg),
    Duplicates(String),
    FindBounded(Reg, usize),
}

// The dispatcher limits globs to 128 bytes. Reserve room for "/**".
pub(super) fn directory(path: &str) -> bool {
    path == "." || (path.len() <= 125 && exact_path(path))
}

// Keep the exact literal in the image so receipt projection can check it
// again after a suspension without trusting a returned path.
pub(super) fn exact_path(path: &str) -> bool {
    !path.contains(['*', '?', '[', ']', '{', '}', '\\'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty() && part != ".")
        && crate::actions::valid("find", &serde_json::json!({"glob":path}).to_string())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Transform {
    Skip(usize),
    Take(usize),
    Reverse,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Op {
    Text(Reg, String),
    Payload(Reg, String),
    ImportQuery(Reg),
    ImportList(Reg),
    Int(Reg, u64),
    Bool(Reg, bool),
    Unit(Reg),
    Move(Reg, Reg),
    Copy(Reg, Reg),
    Require(Vec<Reg>),
    Line(Reg, Reg),
    PageInfo(Reg, Reg, PageField),
    IsEmpty(Reg, Reg),
    Measure {
        dst: Reg,
        src: Reg,
        empty: bool,
    },
    Index {
        dst: Reg,
        src: Reg,
        index: Reg,
        copy: bool,
    },
    Peek {
        dst: Reg,
        src: Reg,
        index: Reg,
    },
    Drop(Reg),
    Array(Reg, Vec<Reg>),
    Pair(Reg, Reg, Reg),
    Record(Reg, Vec<(String, Reg)>),
    Unpack(Reg, Vec<Reg>),
    Split(Reg, Reg, Reg),
    Equal(Reg, Reg, Reg, bool),
    // A missing operand denotes literal zero. It never enters a register.
    Compare(Reg, Option<Reg>, Relation, Option<Reg>),
    Jump(usize),
    Unless(Reg, usize),
    Next(Reg, Reg, usize),
    // Only consume the accumulator when the cursor actually yields an item.
    FoldNext {
        item: Reg,
        list: Reg,
        accumulator: Reg,
        current: Reg,
        exit: usize,
    },
    Transform(Reg, Reg, Transform),
    Try(Reg, Reg),
    Wrap(Reg, Tag, Option<Reg>),
    Test(Reg, Vec<Tag>, Option<Literal>, usize),
    Unwrap(Reg, Reg, Tag, usize),
    Call(Reg, Vec<Request>),
    Collector(Reg, usize),
    Push(Reg, Reg),
    // Move one adapter item into a private queue, optionally gated by a predicate.
    Append(Reg, Reg, Option<Reg>),
    Return(Reg),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cost {
    pub(crate) children: usize,
    pub(crate) parallel: usize,
    pub(crate) pushes: usize,
    pub(crate) page_bytes: usize,
    // Starting with ClosuresV1, include expanded literal and label bytes.
    #[serde(default, skip_serializing_if = "Cost::zero")]
    pub(super) constant_bytes: usize,
    pub(crate) fuel: usize,
}

// Old frames fingerprint the serialized image. Keep the original bytes
// and checksum domain for blocks using only the release A vocabulary.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub enum Profile {
    #[default]
    ReleaseA,
    CollectionsV1,
    NamedV1,
    SharedV1,
    ClosuresV1,
    ExactV1,
    InputsV1,
    LengthsV1,
    MatchesV1,
    ListingV1,
    FoldsV1,
    ContinuationsV1,
    IndexedV1,
    BorrowedV1,
    OrderedV1,
    ImportQueryV1,
    InspectorV1,
    PageInfoV1,
    ImportQueryV2,
    InspectorV2,
    BoundedFindV1,
    ImportQueryV3,
    InspectorV3,
    ImportListV1,
}

impl Profile {
    fn legacy(&self) -> bool {
        *self == Self::ReleaseA
    }

    fn named(self) -> bool {
        self == Self::NamedV1 || self.shared()
    }

    fn shared(self) -> bool {
        self == Self::SharedV1 || self.closures()
    }

    pub(super) fn closures(self) -> bool {
        self == Self::ClosuresV1 || self.exact()
    }

    fn exact(self) -> bool {
        matches!(self, Self::ExactV1 | Self::InputsV1) || self.lengths()
    }

    fn lengths(self) -> bool {
        self == Self::LengthsV1 || self.match_lists()
    }

    fn match_lists(self) -> bool {
        self == Self::MatchesV1 || self.listings()
    }

    fn listings(self) -> bool {
        self == Self::ListingV1 || self.folds()
    }

    fn folds(self) -> bool {
        self == Self::FoldsV1 || self.continuations()
    }

    fn continuations(self) -> bool {
        self == Self::ContinuationsV1 || self.indexed()
    }

    fn indexed(self) -> bool {
        self == Self::IndexedV1 || self.borrowed()
    }

    fn borrowed(self) -> bool {
        self == Self::BorrowedV1 || self.ordered()
    }

    fn ordered(self) -> bool {
        matches!(
            self,
            Self::OrderedV1 | Self::PageInfoV1 | Self::BoundedFindV1
        ) || self.imports()
            || self.inspector()
    }

    pub(super) fn imports(self) -> bool {
        matches!(
            self,
            Self::ImportQueryV1 | Self::ImportQueryV2 | Self::ImportQueryV3 | Self::ImportListV1
        )
    }

    pub(super) fn inspector(self) -> bool {
        matches!(
            self,
            Self::InspectorV1 | Self::InspectorV2 | Self::InspectorV3
        )
    }

    fn bounded_find(self) -> bool {
        matches!(
            self,
            Self::BoundedFindV1 | Self::ImportQueryV3 | Self::InspectorV3
        )
    }

    fn requires_page_info(self) -> bool {
        matches!(
            self,
            Self::PageInfoV1 | Self::ImportQueryV2 | Self::InspectorV2
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Image {
    #[serde(default, skip_serializing_if = "Profile::legacy")]
    profile: Profile,
    pub(crate) source: String,
    #[serde(default, skip_serializing_if = "super::Payloads::is_empty")]
    pub(super) payloads: super::Payloads,
    digest: [u8; 32],
    pub(super) must_handle: Vec<bool>,
    pub(crate) code: Vec<Op>,
    pub(crate) origins: Vec<Range<usize>>,
    pub(crate) cost: Cost,
}

impl Image {
    pub(crate) fn profile(&self) -> Profile {
        self.profile
    }

    pub(crate) fn arguments(&self) -> String {
        serde_json::json!({"source":self.source,"payloads":self.payloads}).to_string()
    }

    pub(crate) fn id(&self) -> String {
        blake3::Hash::from_bytes(self.digest).to_hex().to_string()
    }

    pub(super) fn seal(
        source: &str,
        payloads: super::Payloads,
        profile: Profile,
        must_handle: Vec<bool>,
        code: Vec<Op>,
        origins: Vec<Range<usize>>,
        cost: Cost,
    ) -> Option<Self> {
        let mut image = Self {
            profile,
            source: source.to_owned(),
            payloads,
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
        let mut hash = blake3::Hasher::new_derive_key(match self.profile {
            Profile::ReleaseA => "kaji-rust/1 release-A compiler 1 image 1",
            Profile::CollectionsV1 => "kaji-rust/1 collections-v1 compiler 2 image 2",
            Profile::NamedV1 => "kaji-rust/1 named-v1 compiler 3 image 3",
            Profile::SharedV1 => "kaji-rust/1 shared-v1 compiler 4 image 4",
            Profile::ClosuresV1 => "kaji-rust/1 closures-v1 compiler 5 image 5",
            Profile::ExactV1 => "kaji-rust/1 exact-v1 compiler 6 image 6",
            Profile::InputsV1 => "kaji-rust/1 inputs-v1 compiler 7 image 7",
            Profile::LengthsV1 => "kaji-rust/1 lengths-v1 compiler 8 image 8",
            Profile::MatchesV1 => "kaji-rust/1 matches-v1 compiler 9 image 9",
            Profile::ListingV1 => "kaji-rust/1 listing-v1 compiler 10 image 10",
            Profile::FoldsV1 => "kaji-rust/1 folds-v1 compiler 11 image 11",
            Profile::ContinuationsV1 => "kaji-rust/1 continuations-v1 compiler 12 image 12",
            Profile::IndexedV1 => "kaji-rust/1 indexed-v1 compiler 13 image 13",
            Profile::BorrowedV1 => "kaji-rust/1 borrowed-v1 compiler 14 image 14",
            Profile::OrderedV1 => "kaji-rust/1 ordered-v1 compiler 15 image 15",
            Profile::ImportQueryV1 => "kaji-rust/1 import-query-v1 compiler 16 image 16",
            Profile::InspectorV1 => "kaji-rust/1 inspector-v1 compiler 17 image 17",
            Profile::PageInfoV1 => "kaji-rust/1 page-info-v1 compiler 18 image 18",
            Profile::ImportQueryV2 => "kaji-rust/1 import-query-v2 compiler 18 image 18",
            Profile::InspectorV2 => "kaji-rust/1 inspector-v2 compiler 18 image 18",
            Profile::BoundedFindV1 => "kaji-rust/1 bounded-find-v1 compiler 19 image 19",
            Profile::ImportQueryV3 => "kaji-rust/1 import-query-v3 compiler 19 image 19",
            Profile::InspectorV3 => "kaji-rust/1 inspector-v3 compiler 19 image 19",
            Profile::ImportListV1 => "kaji-rust/1 import-list-v1 compiler 20 image 20",
        });
        if !self.payloads.is_empty() {
            serde_json::to_writer(&mut hash, &self.payloads).ok()?;
        }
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
        self.valid_image() && ownership(&self.code, &self.must_handle).is_ok()
    }

    pub(super) fn register_drops(&self) -> Option<Vec<Mask>> {
        if !self.valid_image() {
            return None;
        }
        verify::drops(&self.code, &self.must_handle)
    }

    fn valid_image(&self) -> bool {
        let n = self.must_handle.len();
        let cost = self.cost;
        (1..=8192).contains(&self.source.len())
            // The list profile includes both page info and bounded find.
            // Older images select their profile by use of these instructions.
            && (self.profile == Profile::ImportListV1 ||
                (self.profile.bounded_find() == self.code.iter().any(Op::uses_bounded_find)
                && (self.profile.bounded_find()
                    || self.profile.requires_page_info() == self.code.iter().any(Op::reads_page_info))))
            && match self.profile {
                Profile::PageInfoV1 | Profile::BoundedFindV1 => true,
                Profile::InspectorV1 | Profile::InspectorV2 | Profile::InspectorV3 => {
                    let mut handles = self.code.iter().filter_map(Op::inspector_handle);
                    handles
                        .next()
                        .is_some_and(|first| handles.all(|handle| handle == first))
                }
                Profile::ImportQueryV1 | Profile::ImportQueryV2 | Profile::ImportQueryV3 | Profile::ImportListV1 => {
                    cost.children >= 1
                        && cost.parallel >= 1
                        && self.payloads.is_empty()
                        && self
                            .code
                            .iter()
                            .filter(|op| matches!(op, Op::ImportQuery(_) | Op::ImportList(_)))
                            .count()
                            == 1
                }
                Profile::OrderedV1 => self.code.iter().any(|op| matches!(op, Op::Compare(..))),
                Profile::BorrowedV1 => self.code.iter().any(|op| matches!(op, Op::Peek { .. })),
                Profile::IndexedV1 => self.code.iter().any(|op| matches!(op, Op::Index { .. })),
                Profile::ContinuationsV1 => self.code.iter().any(Op::continues_read),
                Profile::FoldsV1 => self.code.iter().any(|op| matches!(op, Op::FoldNext { .. })),
                Profile::ListingV1 => self.code.iter().any(Op::lists_directory),
                Profile::MatchesV1 => self.code.iter().any(Op::lists_hits),
                Profile::LengthsV1 => self.code.iter().any(|op| matches!(op, Op::Measure { .. })),
                Profile::InputsV1 => !self.payloads.is_empty(),
                _ => self.payloads.is_empty(),
            }
            && super::valid_payloads(&self.payloads)
            && (1..=MAX_REGISTERS).contains(&n)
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
            && (cost.constant_bytes == 0
                || (self.profile.closures() && cost.constant_bytes <= MAX_OWNED))
            && self
                .code
                .iter()
                .enumerate()
                .all(|(pc, op)| op.valid(pc, &self.code, n, self.profile, &self.payloads))
            && self.checksum() == Some(self.digest)
    }
}

impl Op {
    pub(super) fn uses_bounded_find(&self) -> bool {
        matches!(self, Self::Call(_, requests) if requests.iter().any(|r| matches!(r, Request::FindBounded(..))))
    }

    pub(super) fn reads_page_info(&self) -> bool {
        matches!(self, Self::PageInfo(..))
    }

    pub(super) fn inspector_handle(&self) -> Option<&str> {
        if let Self::Call(_, requests) = self
            && let [Request::Duplicates(handle)] = requests.as_slice()
        {
            Some(handle)
        } else {
            None
        }
    }

    pub(super) fn continues_read(&self) -> bool {
        matches!(self, Self::Call(_, requests) if requests.iter().any(|r| matches!(r, Request::ReadNext(..))))
    }

    pub(super) fn lists_directory(&self) -> bool {
        matches!(self,Self::Call(_,requests) if requests.iter().any(|r|matches!(r,Request::Ls(_))))
    }

    pub(super) fn lists_hits(&self) -> bool {
        matches!(self, Self::Call(_, requests) if requests.iter().any(|r| matches!(r, Request::GrepAll(_) | Request::GrepAllIn(..))))
    }

    // Both admission and the VM charge bytes when guest constants are copied
    // into owned values. Data-dependent receipts incur a separate runtime charge.
    pub(super) fn constant_bytes(&self, payloads: &super::Payloads) -> usize {
        match self {
            Self::Payload(_, name) => payloads.get(name).map_or(0, String::len),
            // Reserve the largest permitted search string before dispatch.
            Self::ImportQuery(_) => 128,
            Self::ImportList(_) => IMPORT_LIST_LIMIT * 128,
            Self::Text(_, s) | Self::Wrap(_, Tag::Variant(s) | Tag::UnitVariant(s), _) => s.len(),
            Self::Record(_, fields) => fields.iter().map(|(name, _)| name.len()).sum(),
            Self::Call(_, requests) => requests
                .iter()
                .map(|r| match r {
                    Request::File(path) | Request::Ls(path) | Request::Duplicates(path) => {
                        path.len()
                    }
                    _ => 0,
                })
                .sum(),
            _ => 0,
        }
    }

    fn valid(
        &self,
        pc: usize,
        code: &[Self],
        n: usize,
        profile: Profile,
        payloads: &super::Payloads,
    ) -> bool {
        use Op::*;
        let forward = |target| pc < target && target < code.len();
        match *self {
            Text(d, ref s) => d < n && s.len() <= 8192,
            Payload(d, ref name) => d < n && payloads.contains_key(name),
            ImportQuery(d) | ImportList(d) => {
                profile.imports()
                    && matches!(self, ImportList(_)) == (profile == Profile::ImportListV1)
                    && d < n
                    && !code[pc + 1..]
                        .iter()
                        .any(|op| matches!(op, Jump(t) if *t <= pc))
            }
            Int(d, v) => {
                d < n
                    && ((1..=65535).contains(&v)
                        || (v == 0
                            && profile.indexed()
                            && matches!(code.get(pc+1), Some(Index { index, .. } | Peek { index, .. }) if *index==d)))
            }
            Bool(d, _) | Unit(d) | Drop(d) | Return(d) => d < n,
            Move(d, r) | Copy(d, r) | Try(d, r) | Push(d, r) => d < n && r < n,
            Append(d, r, flag) => {
                profile.closures() && d < n && r < n && flag.is_none_or(|f| f < n)
            }
            Require(ref regs) => {
                profile.shared() && (1..=16).contains(&regs.len()) && regs.iter().all(|&r| r < n)
            }
            Line(d, r) | IsEmpty(d, r) => profile.shared() && d < n && r < n,
            PageInfo(d, r, _) => d < n && r < n && d != r,
            Measure { dst, src, .. } => profile.lengths() && dst < n && src < n,
            Compare(d, a, _, b) => {
                profile.ordered() && d < n && a.is_none_or(|r| r < n) && b.is_none_or(|r| r < n)
            }
            Peek { .. } if !profile.borrowed() => false,
            Peek { dst, src, index }
            | Index {
                dst, src, index, ..
            } => {
                profile.indexed()
                    && dst < n
                    && src < n
                    && index < n
                    && src != dst
                    && index != dst
                    && src != index
            }
            Array(d, ref regs) => {
                d < n && (1..=32).contains(&regs.len()) && regs.iter().all(|&r| r < n)
            }
            Record(d, ref fields) => {
                profile.named()
                    && d < n
                    && (1..=16).contains(&fields.len())
                    && fields.iter().enumerate().all(|(i, (name, r))| {
                        *r < n
                            && valid_label(name)
                            && fields[..i].iter().all(|(previous, _)| previous != name)
                    })
            }
            Unpack(r, ref fields) => {
                profile.named()
                    && r < n
                    && (1..=16).contains(&fields.len())
                    && fields.iter().all(|d| *d < n)
            }
            Pair(d, a, b) | Split(d, a, b) | Equal(d, a, b, _) => d < n && a < n && b < n,
            Jump(t) => forward(t) || (t < pc && matches!(code[t], Next(..) | FoldNext { .. })),
            Unless(r, t) => r < n && forward(t),
            Next(d, r, t) => d < n && r < n && forward(t),
            FoldNext {
                item,
                list,
                accumulator,
                current,
                exit,
            } => {
                profile.folds()
                    && list != accumulator
                    && list < item
                    && accumulator < item
                    && item < current
                    && current < n
                    && forward(exit)
            }
            Transform(d, r, transform) => {
                profile != Profile::ReleaseA
                    && d < n
                    && r < n
                    && match transform {
                        self::Transform::Reverse => true,
                        self::Transform::Skip(k) | self::Transform::Take(k) => {
                            (1..=32).contains(&k)
                        }
                    }
            }
            Wrap(d, ref tag, r) => {
                d < n && tag.valid(profile) && tag.unit() == r.is_none() && r.is_none_or(|r| r < n)
            }
            Test(r, ref tags, ref literal, t) => {
                r < n
                    && forward(t)
                    && tags.len() <= 32
                    && tags.iter().all(|tag| tag.valid(profile))
                    && match literal {
                        Some(Literal::Int(v)) => (1..=65535).contains(v),
                        Some(Literal::Text(v)) => v.len() <= 8192,
                        _ => true,
                    }
            }
            Unwrap(d, r, ref tag, t) => {
                d < n && r < n && tag.valid(profile) && !tag.unit() && t == pc
            }
            Call(d, ref requests) => {
                d < n
                    && (1..=2).contains(&requests.len())
                    && requests.iter().all(|req| match *req {
                        Request::Duplicates(ref handle) => {
                            profile.inspector()
                                && requests.len() == 1
                                && crate::inspector::valid_handle(handle)
                        }
                        Request::File(ref path) => profile.exact() && exact_path(path),
                        Request::Ls(ref path) => profile.listings() && directory(path),
                        Request::ReadNext(a, b) => profile.continuations() && a < n && b < n,
                        Request::ReadAt(a, b, c) => profile.exact() && a < n && b < n && c < n,
                        Request::GrepAll(q) => profile.match_lists() && q < n,
                        Request::GrepAllIn(file, q) => profile.match_lists() && file < n && q < n,
                        Request::FindBounded(glob, limit) => glob < n && (1..=32).contains(&limit),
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
    fn zero(n: &usize) -> bool {
        *n == 0
    }

    pub(super) fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            children: self.children.checked_add(other.children)?,
            parallel: self.parallel.max(other.parallel),
            pushes: self.pushes.checked_add(other.pushes)?,
            page_bytes: self.page_bytes.checked_add(other.page_bytes)?,
            constant_bytes: self.constant_bytes.checked_add(other.constant_bytes)?,
            fuel: self.fuel.checked_add(other.fuel)?,
        })
    }

    pub(super) fn repeat(self, n: usize) -> Option<Self> {
        if n == 0 {
            return Some(Self::default());
        }
        Some(Self {
            children: self.children.checked_mul(n)?,
            parallel: self.parallel,
            pushes: self.pushes.checked_mul(n)?,
            page_bytes: self.page_bytes.checked_mul(n)?,
            constant_bytes: self.constant_bytes.checked_mul(n)?,
            fuel: self.fuel.checked_mul(n)?,
        })
    }

    pub(super) fn choice(self, other: Self) -> Self {
        Self {
            children: self.children.max(other.children),
            parallel: self.parallel.max(other.parallel),
            pushes: self.pushes.max(other.pushes),
            page_bytes: self.page_bytes.max(other.page_bytes),
            constant_bytes: self.constant_bytes.max(other.constant_bytes),
            fuel: self.fuel.max(other.fuel),
        }
    }
}

mod verify;
pub(super) use verify::{Mask, ownership};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_find_verifies_the_reader_and_limit_even_when_resealed() {
        use crate::guest::check::compile;
        let image = compile(r#"{ Ok(kaji.find("*.rs",9).await?) }"#).unwrap();
        assert_eq!(image.profile, Profile::BoundedFindV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::ReleaseA;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        for limit in [0, 33] {
            let mut bad = image.clone();
            for op in &mut bad.code {
                if let Op::Call(_, requests) = op
                    && let [Request::FindBounded(_, n)] = requests.as_mut_slice()
                {
                    *n = limit;
                }
            }
            bad.digest = bad.checksum().unwrap();
            assert!(!bad.verify());
        }
    }

    #[test]
    fn page_info_requires_a_matching_profile_and_distinct_registers() {
        use crate::guest::check::compile;
        let source = r#"{ let h=kaji.grep("x").await?; let p=kaji.read(h,1).await?; Ok(p.end>0) }"#;
        let image = compile(source).unwrap();
        assert_eq!(image.profile, Profile::PageInfoV1);
        assert!(image.verify());
        for profile in [
            Profile::OrderedV1,
            Profile::InspectorV2,
            Profile::ImportQueryV2,
        ] {
            let mut altered = image.clone();
            altered.profile = profile;
            altered.digest = altered.checksum().unwrap();
            assert!(!altered.verify());
        }
        let mut old = compile("{ Ok(2>1) }").unwrap();
        old.profile = Profile::PageInfoV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());

        let mut aliased = image;
        for op in &mut aliased.code {
            if let Op::PageInfo(dst, src, _) = op {
                *dst = *src;
            }
        }
        aliased.digest = aliased.checksum().unwrap();
        assert!(!aliased.verify());
    }

    #[test]
    fn inspector_images_require_one_valid_pinned_handle_and_single_lane() {
        let trace = "a".repeat(64);
        let source = format!(
            "{{ kaji.duplicates({trace:?}).await?; Ok(kaji.duplicates({trace:?}).await?) }}"
        );
        let image =
            crate::guest::check::compile_inspector(&source, Default::default(), &trace).unwrap();
        assert_eq!(image.profile, Profile::InspectorV1);
        assert!(image.verify());
        let wire = serde_json::to_vec(&image).unwrap();
        assert!(serde_json::from_slice::<Image>(&wire).unwrap().verify());

        let mut old = image.clone();
        old.profile = Profile::OrderedV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());

        let mut upgraded = crate::guest::check::compile("{ Ok(true) }").unwrap();
        upgraded.profile = Profile::InspectorV1;
        upgraded.digest = upgraded.checksum().unwrap();
        assert!(!upgraded.verify());

        let calls: Vec<_> = image
            .code
            .iter()
            .enumerate()
            .filter_map(|(pc, op)| op.inspector_handle().map(|_| pc))
            .collect();
        assert_eq!(calls.len(), 2);
        for bad in ["a".repeat(63), "A".repeat(64), "b".repeat(64)] {
            let mut invalid = image.clone();
            let Op::Call(_, requests) = &mut invalid.code[calls[1]] else {
                unreachable!()
            };
            requests[0] = Request::Duplicates(bad);
            invalid.digest = invalid.checksum().unwrap();
            assert!(!invalid.verify());
        }
        let mut parallel = image.clone();
        let Op::Call(_, requests) = &mut parallel.code[calls[0]] else {
            unreachable!()
        };
        requests.push(Request::Duplicates(trace));
        parallel.digest = parallel.checksum().unwrap();
        assert!(!parallel.verify());

        assert!(!Op::ImportQuery(0).valid(
            0,
            &image.code,
            image.must_handle.len(),
            image.profile,
            &image.payloads,
        ));
    }

    #[test]
    fn collection_instructions_require_the_bound_profile_and_valid_counts() {
        use crate::guest::check::compile;
        let old = compile("{ Ok(1) }").unwrap();
        let wire = serde_json::to_value(&old).unwrap();
        assert!(wire.get("profile").is_none());
        let restored: Image = serde_json::from_value(wire).unwrap();
        assert_eq!(old, restored);
        assert!(restored.verify());

        let image = compile("{ for n in [1,2].into_iter().take(1) {} Ok(true) }").unwrap();
        assert_eq!(image.profile, Profile::CollectionsV1);
        let mut wire = serde_json::to_value(&image).unwrap();
        wire["profile"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<Image>(wire).is_err());
        let mut downgrade = image.clone();
        downgrade.profile = Profile::ReleaseA;
        downgrade.digest = downgrade.checksum().unwrap();
        assert!(!downgrade.verify());
        for invalid in [Transform::Skip(0), Transform::Take(33)] {
            let mut bad = image.clone();
            let op = bad
                .code
                .iter_mut()
                .find_map(|op| match op {
                    Op::Transform(_, _, kind) => Some(kind),
                    _ => None,
                })
                .unwrap();
            *op = invalid;
            bad.digest = bad.checksum().unwrap();
            assert!(!bad.verify());
        }
    }

    #[test]
    fn named_instructions_require_the_named_profile_and_well_formed_fields() {
        use crate::guest::check::compile;
        for source in [
            "{ struct R { a:u64,b:u64 } Ok(R{b:1,a:2}) }",
            "{ enum E { A, B(bool) } Ok(E::B(true)) }",
        ] {
            let image = compile(source).unwrap();
            assert_eq!(image.profile, Profile::NamedV1);
            let mut changed = image.clone();
            changed.profile = Profile::CollectionsV1;
            changed.digest = changed.checksum().unwrap();
            assert!(!changed.verify());
            let mut malformed = image;
            for op in &mut malformed.code {
                match op {
                    Op::Record(_, fields) => fields[0].0 = fields[1].0.clone(),
                    Op::Wrap(_, Tag::Variant(name), _) => name.clear(),
                    _ => (),
                }
            }
            malformed.digest = malformed.checksum().unwrap();
            assert!(!malformed.verify());
        }
    }

    #[test]
    fn shared_reads_require_their_profile_and_live_owners() {
        let image = crate::guest::check::compile(
            r#"{ fn empty(s:&String)->bool {s.is_empty()} let s="x"; Ok(empty(&s)) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::SharedV1);
        assert!(image.verify());
        let mut downgrade = image.clone();
        downgrade.profile = Profile::NamedV1;
        downgrade.digest = downgrade.checksum().unwrap();
        assert!(!downgrade.verify());

        for invalid in [vec![], vec![0; 17], vec![1], vec![image.must_handle.len()]] {
            let mut bad = image.clone();
            let regs = bad
                .code
                .iter_mut()
                .find_map(|op| match op {
                    Op::Require(regs) => Some(regs),
                    _ => None,
                })
                .unwrap();
            *regs = invalid;
            bad.digest = bad.checksum().unwrap();
            assert!(!bad.verify());
        }
    }

    #[test]
    fn indexed_reads_require_their_own_profile_and_valid_registers() {
        let image = crate::guest::check::compile(
            r#"{ let f=kaji.file("a").await?; let p=kaji.read(f,1).await?;
            let xs=[1,2]; Ok((xs.get(1).copied(),kaji.read_next(p,1).await?)) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::IndexedV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::ContinuationsV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut invalid = image;
        for op in &mut invalid.code {
            if let Op::Index { index, .. } = op {
                *index = invalid.must_handle.len();
            }
        }
        invalid.digest = invalid.checksum().unwrap();
        assert!(!invalid.verify());
    }

    #[test]
    fn imported_lists_reserve_the_full_bound_and_require_their_reader() {
        use crate::guest::check::{compile, compile_bound};
        let source = r#"{ let xs=kaji.import_list("docs.lookup","checks").await?;
            for x in xs { let hits=kaji.grep_all(x).await?; }
            Ok(true) }"#;
        assert!(compile(source).is_err());
        let (mut image, field) =
            compile_bound(source, Default::default(), Some("docs.lookup")).unwrap();
        assert_eq!(field.as_deref(), Some("checks"));
        assert_eq!(image.profile, Profile::ImportListV1);
        assert!(image.verify());
        assert_eq!(image.cost.children, 1 + IMPORT_LIST_LIMIT);
        assert_eq!(image.cost.constant_bytes, 128 * IMPORT_LIST_LIMIT);
        let bound = |s: &str| compile_bound(s, Default::default(), Some("docs.lookup"));
        assert!(bound(&source.replace("grep_all(x)", "find(x)")).is_err());
        assert!(
            bound(
                r#"{ for x in [1,2] {
            let xs=kaji.import_list("docs.lookup","checks").await?;
        } Ok(true) }"#
            )
            .is_err()
        );
        let (mixed, _) = bound(
            r#"{
            let xs=kaji.import_list("docs.lookup","checks").await?;
            let files=kaji.find("*.rs",9).await?;
            let h=kaji.grep("x").await?;
            let p=kaji.read(h,1).await?;
            Ok(p.end>0)
        }"#,
        )
        .unwrap();
        assert!(mixed.verify());
        image.profile = Profile::ImportQueryV1;
        image.digest = image.checksum().unwrap();
        assert!(!image.verify());
    }

    #[test]
    fn imported_queries_are_host_only_and_consume_a_call() {
        use crate::guest::check::{compile, compile_bound};
        let source = r#"{let q=kaji.import_query("docs.lookup").await?; Ok(q.len()>0)}"#;
        let bound = |s: &str| compile_bound(s, Default::default(), Some("docs.lookup"));
        assert!(compile(source).is_err());
        assert!(bound("{Ok(true)}").is_err());
        let (image, _) = bound(source).unwrap();
        assert_eq!(image.profile, Profile::ImportQueryV1);
        assert!(image.verify());
        assert_eq!(image.cost.children, 1);
        assert_eq!(image.cost.constant_bytes, 128);
        let mut old = image.clone();
        old.profile = Profile::OrderedV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        old.profile = Profile::ImportListV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut free = image;
        free.cost.children = 0;
        free.cost.parallel = 0;
        free.digest = free.checksum().unwrap();
        assert!(!free.verify());

        let repeated = |count| {
            format!(
                r#"{{
            for v in [{}] {{ let p=kaji.grep("a").await?; }}
            Ok(kaji.import_query("docs.lookup").await?)
        }}"#,
                "1,".repeat(count)
            )
        };
        assert_eq!(bound(&repeated(31)).unwrap().0.cost.children, 32);
        assert_eq!(bound(&repeated(32)).unwrap_err().code, "T008");
    }

    #[test]
    fn ordered_comparisons_require_their_profile_and_valid_operands() {
        use crate::guest::check::compile;
        let source = "{let xs=[1,2]; let n=match xs.get(0){None=>1,Some(x)=>*x}; Ok(n>=1)}";
        let image = compile(source).unwrap();
        assert_eq!(image.profile, Profile::OrderedV1);
        assert!(image.verify());
        let mut downgrade = image.clone();
        downgrade.profile = Profile::BorrowedV1;
        downgrade.digest = downgrade.checksum().unwrap();
        assert!(!downgrade.verify());
        let mut previous = compile(&source.replace("n>=1", "n==1")).unwrap();
        assert_eq!(previous.profile, Profile::BorrowedV1);
        previous.profile = Profile::OrderedV1;
        previous.digest = previous.checksum().unwrap();
        assert!(!previous.verify());
        let mut corrupt = image;
        let op = corrupt
            .code
            .iter_mut()
            .find(|op| matches!(op, Op::Compare(..)))
            .unwrap();
        let Op::Compare(_, left, _, _) = op else {
            unreachable!()
        };
        *left = Some(corrupt.must_handle.len());
        corrupt.digest = corrupt.checksum().unwrap();
        assert!(!corrupt.verify());
    }

    #[test]
    fn borrowed_lookup_requires_live_distinct_registers_and_its_own_profile() {
        use crate::guest::check::compile;
        let old =
            compile("{ let xs=[1,2]; Ok((xs.get(0).copied(),xs.into_iter().nth(1))) }").unwrap();
        assert_eq!(
            old.id(),
            "eb345eb2dca82dfee56a471d68e0642690292a84e2682fa051886ff51cb40125"
        );
        let image = compile(
            "{ let xs=[2,3]; let n=match xs.get(0){None=>1,Some(x)=>*x};
            Ok((n,xs.into_iter().nth(0))) }",
        )
        .unwrap();
        assert_eq!(image.profile, Profile::BorrowedV1);
        assert!(image.verify());
        let mut downgrade = image.clone();
        downgrade.profile = Profile::IndexedV1;
        downgrade.digest = downgrade.checksum().unwrap();
        assert!(!downgrade.verify());
        let mut upgrade = old;
        upgrade.profile = Profile::BorrowedV1;
        upgrade.digest = upgrade.checksum().unwrap();
        assert!(!upgrade.verify());
        let pc = image
            .code
            .iter()
            .position(|op| matches!(op, Op::Peek { .. }))
            .unwrap();
        let Op::Peek { dst, src, index } = image.code[pc] else {
            unreachable!()
        };
        for (dst, src, index) in [
            (src, src, index),
            (index, src, index),
            (dst, index, index),
            (dst, image.must_handle.len(), index),
            (dst, src, src),
        ] {
            let mut invalid = image.clone();
            invalid.code[pc] = Op::Peek { dst, src, index };
            invalid.digest = invalid.checksum().unwrap();
            assert!(!invalid.verify());
        }
    }

    #[test]
    fn continuing_a_read_requires_the_continuations_profile() {
        let mut image = crate::guest::check::compile(
            r#"{ let f = kaji.file("a").await?;
            let p = kaji.read(f,1).await?;
            let label = ["a","b"].into_iter().fold("", |_,name| name);
            Ok((label, kaji.read_next(p,1).await?)) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::ContinuationsV1);
        assert!(image.verify());
        image.profile = Profile::FoldsV1;
        image.digest = image.checksum().unwrap();
        assert!(!image.verify());
    }

    #[test]
    fn folds_reject_downgrade_and_aliasing_even_with_a_new_digest() {
        let image = crate::guest::check::compile(
            r#"{ let names=kaji.ls(".").await?;
            Ok(names.into_iter().fold("", |_,name| name)) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::FoldsV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::ListingV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut alias = image;
        for op in &mut alias.code {
            if let Op::FoldNext { item, current, .. } = op {
                *current = *item;
            }
        }
        alias.digest = alias.checksum().unwrap();
        assert!(!alias.verify());
    }

    #[test]
    fn callbacks_require_their_profile_and_a_separately_owned_predicate() {
        let image = crate::guest::check::compile(
            "{ for x in [1,2].into_iter().map(|n| n).filter(|n| *n == 2) {} Ok(true) }",
        )
        .unwrap();
        assert_eq!(image.profile, Profile::ClosuresV1);
        let bytes = serde_json::to_vec(&image).unwrap();
        assert!(serde_json::from_slice::<Image>(&bytes).unwrap().verify());
        let mut old = image.clone();
        old.profile = Profile::SharedV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut invalid = image;
        for op in &mut invalid.code {
            if let Op::Append(_, item, Some(flag)) = op {
                *flag = *item;
            }
        }
        invalid.digest = invalid.checksum().unwrap();
        assert!(!invalid.verify());
    }

    #[test]
    fn exact_requests_reject_downgrades_and_wildcards_even_with_a_new_checksum() {
        let image = crate::guest::check::compile(
            r#"{ let f=kaji.file("demo").await?; Ok(kaji.read_at(f,1,1).await?) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::ExactV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::ClosuresV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut invalid = image;
        for op in &mut invalid.code {
            if let Op::Call(_, requests) = op
                && let Request::File(path) = &mut requests[0]
            {
                *path = "dem*".into();
            }
        }
        invalid.digest = invalid.checksum().unwrap();
        assert!(!invalid.verify());
    }

    #[test]
    fn listing_images_recheck_the_profile_and_directory_on_restore() {
        let image=crate::guest::check::compile(
            r#"{ let files=kaji.ls("src").await?; let hits=kaji.grep_all("fn").await?; Ok((files.len(),hits.len())) }"#,
        ).unwrap();
        assert_eq!(image.profile, Profile::ListingV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::MatchesV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut invalid = image;
        for op in &mut invalid.code {
            if let Op::Call(_, reqs) = op
                && let Request::Ls(path) = &mut reqs[0]
            {
                *path = "s**".into();
            }
        }
        invalid.digest = invalid.checksum().unwrap();
        assert!(!invalid.verify());
    }

    #[test]
    fn match_lists_require_their_own_reader_even_with_a_matching_digest() {
        let mut image = crate::guest::check::compile(
            r#"{ let hits=kaji.grep_all("call").await?; Ok(hits.len()) }"#,
        )
        .unwrap();
        assert_eq!(image.profile, Profile::MatchesV1);
        assert!(image.verify());
        image.profile = Profile::LengthsV1;
        image.digest = image.checksum().unwrap();
        assert!(!image.verify());
    }

    #[test]
    fn sequence_lengths_require_their_own_reader_even_with_a_matching_digest() {
        let image = crate::guest::check::compile("{ let xs=[1,2]; Ok(xs.len()) }").unwrap();
        assert_eq!(image.profile, Profile::LengthsV1);
        assert!(image.verify());
        let mut old = image.clone();
        old.profile = Profile::ExactV1;
        old.digest = old.checksum().unwrap();
        assert!(!old.verify());
        let mut invalid = image;
        for op in &mut invalid.code {
            if let Op::Measure { src, .. } = op {
                *src = invalid.must_handle.len();
            }
        }
        invalid.digest = invalid.checksum().unwrap();
        assert!(!invalid.verify());
    }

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
