//! Trusted fixture. All ranges index the exact input bytes.
use super::*;

#[derive(Debug, Serialize)]
pub(super) struct Diagnostic {
    pub(super) code: &'static str,
    phase: &'static str,
    primary: Range<usize>,
    related: Option<Range<usize>>,
    expected: Option<Kind>,
    actual: Option<Kind>,
    fix: Option<Insertion>,
}

#[derive(Debug, Serialize)]
struct Insertion {
    at: usize,
    text: &'static str,
}

impl Diagnostic {
    fn new(code: &'static str, phase: &'static str, primary: Range<usize>) -> Self {
        Self {
            code,
            phase,
            primary,
            related: None,
            expected: None,
            actual: None,
            fix: None,
        }
    }

    pub(super) fn missing_await(call: &syn::ExprMethodCall) -> Self {
        let primary = call.span().byte_range();
        let at = primary.end;
        Self {
            fix: Some(Insertion { at, text: ".await" }),
            ..Self::new("A001", "check", primary)
        }
    }

    pub(super) fn branches(first: &Block, second: &Expr, expected: Kind, actual: Kind) -> Self {
        Self {
            related: Some(first.span().byte_range()),
            expected: Some(expected),
            actual: Some(actual),
            ..Self::new("T002", "check", second.span().byte_range())
        }
    }
}

pub(super) struct Mapped<'a> {
    pub(super) program: Verified,
    source: &'a str,
    origins: Vec<Range<usize>>,
}
impl Mapped<'_> {
    fn snippet(&self, pc: usize) -> Option<&str> {
        self.source.get(self.origins.get(pc)?.clone())
    }
}

pub(super) fn inspect(src: &str) -> std::result::Result<Mapped<'_>, Diagnostic> {
    let whole = 0..src.len();
    if src.len() > 4096 {
        return Err(Diagnostic::new("L001", "parse", whole));
    }
    let block = syn::parse_str::<Block>(src)
        .map_err(|e| Diagnostic::new("P001", "parse", e.span().byte_range()))?;
    let mut check = Check(true);
    check.visit_block(&block);
    if !check.0 {
        return Err(Diagnostic::new("S001", "profile", whole));
    }
    let mut b = Builder {
        origin: whole.clone(),
        origins: vec![],
        problem: None,
        p: Plan {
            types: vec![],
            pool: vec![],
            ranges: BTreeMap::new(),
            code: vec![],
            output: Page,
        },
        names: BTreeMap::new(),
        loops: vec![],
    };
    if let Err(reason) = b.lower(&block) {
        let code = match reason {
            "unbound" => "N001",
            "code limit" | "register limit" | "constant limit" => "L002",
            _ => "C001",
        };
        return Err(b
            .problem
            .unwrap_or_else(|| Diagnostic::new(code, "lower", b.origin)));
    }
    let program =
        verify(assemble(b.p)).map_err(|_| Diagnostic::new("V001", "verify", whole.clone()))?;
    let mapped = Mapped {
        program,
        source: src,
        origins: b.origins,
    };
    if mapped.origins.len() != mapped.program.image.words.len()
        || (0..mapped.origins.len()).any(|pc| mapped.snippet(pc).is_none())
    {
        return Err(Diagnostic::new("V002", "verify", whole));
    }
    Ok(mapped)
}

// The harness owns the proposed insertion and the exact base snapshot.
// An agent selects the fix. It cannot supply offsets through this API.
struct Proposal<'a> {
    base: &'a str,
    revision: u64,
    insertion: Insertion,
}
impl<'a> Proposal<'a> {
    fn for_source(base: &'a str, revision: u64) -> Option<Self> {
        let insertion = inspect(base).err()?.fix?;
        Some(Self {
            base,
            revision,
            insertion,
        })
    }
    fn accept(self, current: &str, revision: u64, remaining: &mut u8) -> Result<String> {
        if self.revision != revision || self.base != current {
            return Err("stale");
        }
        *remaining = remaining.checked_sub(1).ok_or("exhausted")?;
        let Insertion { at, text } = self.insertion;
        if !current.is_char_boundary(at) || current.len() + text.len() > 4096 {
            return Err("invalid edit");
        }
        let mut next = current.to_owned();
        next.insert_str(at, text);
        Ok(next)
    }
}

#[test]
fn unicode_crlf_repair_then_execute_once() {
    let bad = "{\r\n // 🦀 café\r\n Ok(kaji.read(1)?)\r\n}";
    let d = inspect(bad).err().unwrap();
    assert_eq!(&bad[d.primary.clone()], "kaji.read(1)");
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["code"], "A001");
    assert_eq!(json["fix"]["at"], bad.find('?').unwrap());
    let fixed = Proposal::for_source(bad, 7)
        .unwrap()
        .accept(bad, 7, &mut 1)
        .unwrap();
    let m = inspect(&fixed).unwrap();
    assert_eq!(m.snippet(0), Some("kaji.read(1).await?"));
    assert_eq!(m.snippet(1), Some("Ok(kaji.read(1).await?)"));
    assert_eq!(m.snippet(2), None);
    let mut db = open(Path::new(":memory:"), &m.program);
    assert_eq!(
        finish(&mut db, &m.program).0,
        V::Text(FILE.lines().next().unwrap().into())
    );
    assert_eq!(load(&db).1.ordinal, 1);
}

#[test]
fn incompatible_tails_have_two_origins_and_no_fix() {
    let src = SOURCE.replace("fallback\n", "found\n");
    let d = inspect(&src).err().unwrap();
    assert_eq!(
        (d.code, d.expected, d.actual),
        ("T002", Some(Page), Some(Bool))
    );
    assert!(src[d.primary].contains("found"));
    assert!(src[d.related.unwrap()].contains("read(28)"));
    assert!(d.fix.is_none());
}

#[test]
fn stale_edits_and_invalid_boundaries_are_rejected() {
    let src = "{/*🦀*/ Ok(kaji.read(1)?)}";
    let proposal = || Proposal::for_source(src, 1).unwrap();
    let mut left = 2;
    assert_eq!(proposal().accept(src, 2, &mut left), Err("stale"));
    assert_eq!(proposal().accept("different", 1, &mut left), Err("stale"));
    assert_eq!(left, 2);
    let mut corrupt = proposal();
    corrupt.insertion.at = src.find('🦀').unwrap() + 1;
    assert_eq!(corrupt.accept(src, 1, &mut left), Err("invalid edit"));
}

#[test]
fn each_candidate_must_pass_the_whole_frontend() {
    let bad = "{ let x=kaji.read(1)?; Ok(kaji.read(2)?) }";
    let mut left = 1;
    let next = Proposal::for_source(bad, 1)
        .unwrap()
        .accept(bad, 1, &mut left)
        .unwrap();
    let d = inspect(&next).err().unwrap();
    assert_eq!(&next[d.primary], "kaji.read(2)");
    assert_eq!(
        Proposal::for_source(&next, 2)
            .unwrap()
            .accept(&next, 2, &mut left),
        Err("exhausted")
    );
}

#[test]
fn map_join_and_resume_to_the_same_source() {
    let m = inspect(LOOP).unwrap();
    let mut db = open(Path::new(":memory:"), &m.program);
    let mut pcs = vec![];
    while load(&db).1.done.is_none() {
        let frame = load(&db).1;
        if frame.pending.is_some() {
            assert!(m.snippet(frame.pc).unwrap().starts_with("kaji.join2("));
            pcs.push((frame.pc, frame.ordinal));
        }
        tick(&mut db, &m.program);
    }
    assert!(!pcs.is_empty());
    assert!(pcs.iter().all(|p| p.0 == pcs[0].0));
    assert_ne!(pcs.first(), pcs.last());
}

#[test]
fn repeated_calls_get_distinct_spans_and_parse_errors_stay_local() {
    let src = "{ let p=kaji.read(1).await?; Ok(kaji.read(1)?) }";
    let d = inspect(src).err().unwrap();
    assert_eq!(d.primary.start, src.rfind("kaji").unwrap());
    let d = inspect("{ Ok(;) }").err().unwrap();
    assert_eq!(d.code, "P001");
    assert!(d.fix.is_none());
}

#[test]
fn repaired_source_can_still_fail_verification() {
    let bad = "{ let p = kaji.read(1)?; let taken = p; Ok(p) }";
    let fixed = Proposal::for_source(bad, 1)
        .unwrap()
        .accept(bad, 1, &mut 1)
        .unwrap();
    let failure = inspect(&fixed).err().unwrap();
    assert_eq!(failure.code, "V001");
    assert!(failure.fix.is_none());
}
