//! Small trusted compiler exercise. No sandbox or disk persistence.
#[path = "bytecode/unified.rs"]
mod unified;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use syn::{Expr, Lit, Pat, Stmt};

type Result<T> = std::result::Result<T, &'static str>;
const SOURCE: &str = include_str!("../bytecode-guest.rs");
// The guest requests a fixed line in the recorded CLI fixture.
const FILE: &str = include_str!("../../../../../tests/fixtures/inspect/repo/tests/cli.rs");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ty {
    Bool,
    Page,
}
#[derive(Clone, Copy)]
struct Reg {
    id: u8,
    ty: Ty,
}
enum Ir {
    Read(Reg, u8),
    Exists(Reg, u8),
    Assign(Reg, Reg),
    Unless(Reg, usize),
    Jump(usize),
    Return(Reg),
}

#[derive(Default)]
struct Builder {
    locals: BTreeMap<String, Reg>,
    types: Vec<Ty>,
    constants: Vec<String>,
    code: Vec<Ir>,
}
impl Builder {
    fn alloc(&mut self, ty: Ty) -> Result<Reg> {
        if self.types.len() >= 32 {
            return Err("register limit");
        }
        let id = self.types.len() as u8;
        self.types.push(ty);
        Ok(Reg { id, ty })
    }

    fn expr(&mut self, e: &Expr) -> Result<Reg> {
        match e {
            Expr::Path(p) if p.attrs.is_empty() && p.qself.is_none() => {
                let key = p.path.get_ident().ok_or("local required")?.to_string();
                self.locals.get(&key).copied().ok_or("unbound")
            }
            Expr::Try(t) if t.attrs.is_empty() => {
                let Expr::Await(a) = t.expr.as_ref() else {
                    return Err("await required");
                };
                let Expr::MethodCall(m) = a.base.as_ref() else {
                    return Err("tool required");
                };
                if !a.attrs.is_empty()
                    || !m.attrs.is_empty()
                    || m.turbofish.is_some()
                    || m.args.len() != 1
                    || *m.receiver != syn::parse_str::<Expr>("kaji").unwrap()
                {
                    return Err("tool shape");
                }
                let Expr::Lit(lit) = &m.args[0] else {
                    return Err("literal required");
                };
                if !lit.attrs.is_empty() {
                    return Err("attribute");
                }
                match (&lit.lit, m.method.to_string().as_str()) {
                    (Lit::Int(n), "read") if n.suffix().is_empty() => {
                        let line = n.base10_parse::<u8>().map_err(|_| "line")?;
                        if line == 0 {
                            return Err("line");
                        }
                        let r = self.alloc(Ty::Page)?;
                        self.code.push(Ir::Read(r, line));
                        Ok(r)
                    }
                    (Lit::Str(s), "exists")
                        if s.suffix().is_empty() && (1..=80).contains(&s.value().len()) =>
                    {
                        let r = self.alloc(Ty::Bool)?;
                        self.code.push(Ir::Exists(r, self.constants.len() as u8));
                        self.constants.push(s.value());
                        Ok(r)
                    }
                    _ => Err("tool signature"),
                }
            }
            Expr::If(i) if i.attrs.is_empty() => {
                let cond = self.expr(&i.cond)?;
                if cond.ty != Ty::Bool {
                    return Err("condition type");
                }
                let Some((_, other)) = &i.else_branch else {
                    return Err("missing else");
                };
                let Expr::Block(b) = other.as_ref() else {
                    return Err("else block");
                };
                if !b.attrs.is_empty() || b.label.is_some() {
                    return Err("block shape");
                }
                let branch = self.code.len();
                self.code.push(Ir::Unless(cond, 0));
                let left = self.arm(&i.then_branch)?;
                let dst = self.alloc(left.ty)?;
                self.code.push(Ir::Assign(dst, left));
                let jump = self.code.len();
                self.code.push(Ir::Jump(0));
                self.code[branch] = Ir::Unless(cond, self.code.len());
                let right = self.arm(&b.block)?;
                if right.ty != dst.ty {
                    return Err("arm types");
                }
                self.code.push(Ir::Assign(dst, right));
                self.code[jump] = Ir::Jump(self.code.len());
                Ok(dst)
            }
            _ => Err("unsupported expression"),
        }
    }
    fn arm(&mut self, block: &syn::Block) -> Result<Reg> {
        let [Stmt::Expr(e, None)] = block.stmts.as_slice() else {
            return Err("one arm expression");
        };
        self.expr(e)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Image {
    types: Vec<u8>,
    pool: Vec<String>,
    bytes: Vec<u8>,
}
const READ: u8 = 1;
const EXISTS: u8 = 2;
const MOVE: u8 = 3;
const COPY: u8 = 4;
const UNLESS: u8 = 5;
const JUMP: u8 = 6;
const RET: u8 = 7;

fn lower(src: &str) -> Result<Builder> {
    if src.len() > 2048 {
        return Err("source limit");
    }
    let block = syn::parse_str::<syn::Block>(src).map_err(|_| "syntax")?;
    let Some((Stmt::Expr(Expr::Call(ret), None), body)) = block.stmts.split_last() else {
        return Err("tail");
    };
    let mut b = Builder::default();
    for stmt in body {
        let Stmt::Local(l) = stmt else {
            return Err("let required");
        };
        let Pat::Ident(id) = &l.pat else {
            return Err("name");
        };
        let init = l.init.as_ref().ok_or("initializer")?;
        let key = id.ident.to_string();
        if !l.attrs.is_empty()
            || !id.attrs.is_empty()
            || id.by_ref.is_some()
            || id.subpat.is_some()
            || id.mutability.is_some()
            || init.diverge.is_some()
            || key.starts_with("r#")
            || matches!(key.as_str(), "kaji" | "Ok")
            || b.locals.contains_key(&key)
        {
            return Err("binding");
        }
        let value = b.expr(&init.expr)?;
        let local = b.alloc(value.ty)?;
        b.code.push(Ir::Assign(local, value));
        b.locals.insert(key, local);
    }
    if !ret.attrs.is_empty()
        || *ret.func != syn::parse_str::<Expr>("Ok").unwrap()
        || ret.args.len() != 1
    {
        return Err("expected Ok");
    }
    let result = b.expr(&ret.args[0])?;
    if result.ty != Ty::Page {
        return Err("return type");
    }
    b.code.push(Ir::Return(result));
    Ok(b)
}

fn encode(b: Builder) -> Result<Image> {
    if b.code.len() > 128 {
        return Err("instruction limit");
    }
    let mut bytes = vec![];
    for op in b.code {
        let word = match op {
            Ir::Read(d, n) => [READ, d.id, n, 0],
            Ir::Exists(d, k) => [EXISTS, d.id, k, 0],
            Ir::Assign(d, s) => [if s.ty == Ty::Page { MOVE } else { COPY }, d.id, s.id, 0],
            Ir::Unless(c, target) => [UNLESS, c.id, target as u8, 0],
            Ir::Jump(target) => [JUMP, target as u8, 0, 0],
            Ir::Return(r) => [RET, r.id, 0, 0],
        };
        bytes.extend(word);
    }
    Ok(Image {
        types: b
            .types
            .into_iter()
            .map(|t| if t == Ty::Page { 1 } else { 0 })
            .collect(),
        pool: b.constants,
        bytes,
    })
}

struct Verified(Image);
fn verify(image: Image) -> Result<Verified> {
    let n = image.bytes.len() / 4;
    if !(1..=128).contains(&n)
        || image.bytes.len() != 4 * n
        || image.types.len() > 32
        || image.types.iter().any(|t| *t > 1)
        || image.pool.len() > 32
        || image.pool.iter().any(|v| !(1..=80).contains(&v.len()))
    {
        return Err("layout");
    }
    // At each merge use intersection for definite availability, union for prior definitions.
    let mut incoming = vec![None; n];
    incoming[0] = Some((0u32, 0u32));
    for (pc, word) in image.bytes.as_chunks::<4>().0.iter().enumerate() {
        let (mut live, mut defined) = incoming[pc].ok_or("unreachable")?;
        let [op, a, b, 0] = *word else {
            return Err("padding");
        };
        let bit = |r: u8, ty: u8| -> Result<u32> {
            if image.types.get(r as usize) != Some(&ty) {
                return Err("register type");
            }
            Ok(1 << r)
        };
        let use_reg = |r, ty| -> Result<u32> {
            let mask = bit(r, ty)?;
            if live & mask == 0 {
                return Err("moved or uninitialized");
            }
            Ok(mask)
        };
        let mut edges = vec![pc + 1];
        match op {
            READ | EXISTS | MOVE | COPY => {
                let ty = u8::from(matches!(op, READ | MOVE));
                let dest = bit(a, ty)?;
                if defined & dest != 0 {
                    return Err("redefinition");
                }
                match op {
                    READ if b == 0 => return Err("line"),
                    EXISTS if b as usize >= image.pool.len() => return Err("constant"),
                    MOVE => live &= !use_reg(b, 1)?,
                    COPY => {
                        use_reg(b, 0)?;
                    }
                    _ => (),
                }
                live |= dest;
                defined |= dest;
            }
            UNLESS => {
                use_reg(a, 0)?;
                edges.push(b as usize);
            }
            JUMP if b == 0 => edges[0] = a as usize,
            RET if b == 0 => {
                use_reg(a, 1)?;
                edges.clear();
            }
            _ => return Err("opcode"),
        }
        for target in edges {
            if target <= pc || target >= n {
                return Err("bad edge");
            }
            let (all, any) = incoming[target].unwrap_or((u32::MAX, 0));
            incoming[target] = Some((all & live, any | defined));
        }
    }
    Ok(Verified(image))
}
fn compile(src: &str) -> Result<Verified> {
    verify(encode(lower(src)?)?)
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Value {
    Bool(bool),
    Page(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Ticket {
    run: u64,
    ordinal: u32,
    pc: usize,
}
#[derive(Serialize, Deserialize)]
struct Frame {
    run: u64,
    pc: usize,
    ordinal: u32,
    fuel: u32,
    regs: Vec<Option<Value>>,
    waiting: Option<Ticket>,
    done: bool,
}
enum Step {
    Call(Ticket),
    Done(String),
}
impl Frame {
    fn new(code: &Verified) -> Self {
        Self {
            run: 91,
            pc: 0,
            ordinal: 0,
            fuel: 128,
            regs: (0..code.0.types.len()).map(|_| None).collect(),
            waiting: None,
            done: false,
        }
    }
    fn step(&mut self, code: &Verified) -> Result<Step> {
        if self.done || self.waiting.is_some() {
            return Err("not runnable");
        }
        loop {
            self.fuel = self.fuel.checked_sub(1).ok_or("fuel")?;
            let [op, a, b, _] = instruction(code, self.pc);
            let (x, y) = (a as usize, b as usize);
            match op {
                READ | EXISTS => {
                    let t = Ticket {
                        run: self.run,
                        ordinal: self.ordinal,
                        pc: self.pc,
                    };
                    self.ordinal += 1;
                    self.waiting = Some(t);
                    return Ok(Step::Call(t));
                }
                MOVE => self.regs[x] = self.regs[y].take(),
                COPY => {
                    let Some(Value::Bool(v)) = self.regs[y] else {
                        return Err("frame");
                    };
                    self.regs[x] = Some(Value::Bool(v));
                }
                UNLESS => {
                    let Some(Value::Bool(v)) = self.regs[x] else {
                        return Err("frame");
                    };
                    if !v {
                        self.pc = y;
                        continue;
                    }
                }
                JUMP => {
                    self.pc = x;
                    continue;
                }
                RET => {
                    let Some(Value::Page(page)) = self.regs[x].take() else {
                        return Err("frame");
                    };
                    self.done = true;
                    return Ok(Step::Done(page));
                }
                _ => unreachable!(),
            }
            self.pc += 1;
        }
    }
    fn resume(&mut self, code: &Verified, t: Ticket, result: Result<Value>) -> Result<()> {
        if self.waiting != Some(t) {
            return Err("ticket");
        }
        let [op, d, _, _] = instruction(code, t.pc);
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                self.waiting = None;
                self.done = true;
                return Err(e);
            }
        };
        if !matches!(
            (op, &value),
            (READ, Value::Page(_)) | (EXISTS, Value::Bool(_))
        ) {
            return Err("receipt type");
        }
        self.regs[d as usize] = Some(value);
        self.waiting = None;
        self.pc += 1;
        Ok(())
    }
}
fn instruction(code: &Verified, pc: usize) -> [u8; 4] {
    code.0.bytes[pc * 4..pc * 4 + 4].try_into().unwrap()
}

// Round-trip trusted local checkpoints only. The production loader needs a frame verifier.
fn restore(bytes: &[u8], code: &Verified) -> Result<Frame> {
    let (saved, f): (Image, Frame) = serde_json::from_slice(bytes).map_err(|_| "checkpoint")?;
    if saved != code.0 {
        return Err("image changed");
    }
    Ok(f)
}
struct Sdk;
impl Sdk {
    async fn read(&self, line: u8) -> Result<String> {
        tokio::task::yield_now().await;
        FILE.lines()
            .nth(line as usize - 1)
            .map(str::to_owned)
            .ok_or("missing")
    }
    async fn exists(&self, s: &str) -> Result<bool> {
        tokio::task::yield_now().await;
        Ok(FILE.contains(s))
    }
}
async fn reference(kaji: Sdk) -> Result<String> {
    include!("../bytecode-guest.rs")
}

async fn run(src: &str) -> Result<(String, Vec<usize>)> {
    let code = compile(src)?;
    let mut frame = Frame::new(&code);
    let mut trace = vec![];
    loop {
        match frame.step(&code)? {
            Step::Done(page) => return Ok((page, trace)),
            Step::Call(t) => {
                trace.push(t.pc);
                let [op, _, arg, _] = instruction(&code, t.pc);
                let result = if op == READ {
                    Sdk.read(arg).await.map(Value::Page)
                } else {
                    Sdk.exists(&code.0.pool[arg as usize])
                        .await
                        .map(Value::Bool)
                };
                let snapshot = serde_json::to_vec(&(&code.0, &frame)).unwrap();
                frame = restore(&snapshot, &code)?;
                assert!(frame.step(&code).is_err());
                frame.resume(&code, t, result)?;
            }
        }
    }
}

#[test]
fn true_path_matches_rust_and_false_skips_read() {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let (page, trace) = run(SOURCE).await.unwrap();
            assert_eq!(page, reference(Sdk).await.unwrap());
            assert_eq!(page, "fn rejects_extra_arguments() {");
            assert_eq!(trace, [0, 2, 5]);
            let (page, trace) = run(&SOURCE.replace("fn rejects_extra_arguments", "absent"))
                .await
                .unwrap();
            assert_eq!(page, FILE.lines().next().unwrap());
            assert_eq!(trace, [0, 2]);
        });
}
#[test]
fn path_sensitive_ownership() {
    assert!(matches!(
        compile(&SOURCE.replace("Ok(page)", "Ok(fallback)")),
        Err("moved or uninitialized")
    ));
    assert!(compile(&SOURCE.replace("kaji.read(28).await?", "fallback")).is_ok());
    assert!(compile(&SOURCE.replace("Ok(page)", "Ok(if found { page } else { page })")).is_ok());
}
#[test]
fn type_check_every_branch() {
    assert!(matches!(
        compile(&SOURCE.replace("if found", "if fallback")),
        Err("condition type")
    ));
    assert!(matches!(
        compile(&SOURCE.replace("kaji.read(28).await?", "found")),
        Err("arm types")
    ));
    assert!(compile(&SOURCE.replace("read(28)", "write(28)")).is_err());
}
#[test]
fn corrupt_bytecode_is_rejected() {
    for (i, v) in [
        (0, 99),
        (1, 255),
        (3, 1),
        (16, 4),
        (18, 0),
        (18, 255),
        (9, 0),
        (10, 99),
        (4, COPY),
        (6, 31),
    ] {
        let mut img = encode(lower(SOURCE).unwrap()).unwrap();
        img.bytes[i] = v;
        assert!(verify(img).is_err(), "byte {i}");
    }
}
#[test]
fn duplicate_wrong_type_and_stale_resume() {
    let code = compile(SOURCE).unwrap();
    let mut f = Frame::new(&code);
    let Step::Call(t) = f.step(&code).unwrap() else {
        panic!()
    };
    assert!(
        f.resume(&code, Ticket { run: 92, ..t }, Ok(Value::Page("x".into())))
            .is_err()
    );
    assert!(f.resume(&code, t, Ok(Value::Bool(true))).is_err());
    f.resume(&code, t, Ok(Value::Page("x".into()))).unwrap();
    assert!(f.resume(&code, t, Ok(Value::Page("again".into()))).is_err());
    assert_eq!(f.pc, 1);
}
#[test]
fn changed_image_and_zero_fuel_block_progress() {
    let code = compile(SOURCE).unwrap();
    let mut f = Frame::new(&code);
    f.fuel = 0;
    let bytes = serde_json::to_vec(&(&code.0, &f)).unwrap();
    let changed = compile(&SOURCE.replace("read(28)", "read(29)")).unwrap();
    assert!(restore(&bytes, &changed).is_err());
    assert!(matches!(
        restore(&bytes, &code).unwrap().step(&code),
        Err("fuel")
    ));
}
#[test]
fn tool_error_terminates_continuation() {
    let code = compile(SOURCE).unwrap();
    let mut f = Frame::new(&code);
    let Step::Call(t) = f.step(&code).unwrap() else {
        panic!()
    };
    assert_eq!(f.resume(&code, t, Err("denied")), Err("denied"));
    assert!(f.step(&code).is_err());
}

#[test]
fn published_trace_matches_the_emitted_image() {
    let document = include_str!("../../../rust-bytecode.md");
    let rows = document
        .split("| PC | Decimal bytes | Meaning |")
        .nth(1)
        .unwrap();
    let mut bytes = Vec::new();
    for (pc, row) in rows
        .lines()
        .skip(2)
        .take_while(|s| s.starts_with('|'))
        .enumerate()
    {
        let mut fields = row.split('|').skip(1);
        assert_eq!(fields.next().unwrap().trim().parse::<usize>().unwrap(), pc);
        let word: Vec<u8> = fields
            .next()
            .unwrap()
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        assert_eq!(word.len(), 4);
        bytes.extend(word);
    }
    assert_eq!(compile(SOURCE).unwrap().0.bytes, bytes);
}
