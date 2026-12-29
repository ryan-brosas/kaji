//! The incoming state is a union of possible vacancy and possible ownership.
//! A read requires definite ownership, a write requires definite vacancy.
//! Re-enqueue changed headers until every back edge agrees.
use super::{Op, Reg, Request, Tag};
use std::collections::VecDeque;

const EMPTY: u8 = 1;
const VALUE: u8 = 2;
const ERROR: u8 = 4;
const OWNED: u8 = VALUE | ERROR;

// Record the same operands that the forward verifier checked. A register
// needed by either successor stays live until the branch selects a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::guest) struct Mask([u64; super::MAX_REGISTERS.div_ceil(64)]);

impl Mask {
    fn insert(&mut self, r: Reg) {
        self.0[r / 64] |= 1 << (r % 64);
    }

    pub(in crate::guest) fn clear<T>(&self, registers: &mut [Option<T>]) {
        for (i, &word) in self.0.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                registers[64 * i + bits.trailing_zeros() as usize] = None;
                bits &= bits - 1;
            }
        }
    }
}

#[derive(Default)]
struct Access {
    read: Mask,
    written: Mask,
}

struct Slots<'a>(Vec<u8>, Option<&'a mut Access>);

impl Slots<'_> {
    fn require(&mut self, reg: Reg) -> Result<(), &'static str> {
        if self.0.get(reg).is_some_and(|s| s & EMPTY == 0) {
            if let Some(access) = &mut self.1 {
                access.read.insert(reg);
            }
            Ok(())
        } else {
            Err("T004")
        }
    }
    fn take(&mut self, reg: Reg) -> Result<u8, &'static str> {
        self.require(reg)?;
        Ok(std::mem::replace(&mut self.0[reg], EMPTY))
    }
    fn put(&mut self, reg: Reg) -> Result<(), &'static str> {
        if self.0.get(reg) != Some(&EMPTY) {
            return Err("V001");
        }
        self.0[reg] = VALUE;
        if let Some(access) = &mut self.1 {
            access.written.insert(reg);
        }
        Ok(())
    }
    fn step(&mut self, op: &Op) -> Result<(), &'static str> {
        use Op::*;
        match *op {
            Text(d, _)
            | Payload(d, _)
            | ImportQuery(d)
            | ImportList(d)
            | Int(d, _)
            | Bool(d, _)
            | Unit(d)
            | Collector(d, _) => self.put(d)?,
            Move(d, r) => {
                let state = self.take(r)?;
                self.put(d)?;
                self.0[d] = state;
            }
            Try(d, r) | Unwrap(d, r, _, _) | Transform(d, r, _) => {
                self.take(r)?;
                self.put(d)?;
            }
            Require(ref regs) => {
                for &r in regs {
                    self.require(r)?;
                }
            }
            Copy(d, r)
            | Line(d, r)
            | PageInfo(d, r, _)
            | IsEmpty(d, r)
            | Measure { dst: d, src: r, .. } => {
                self.require(r)?;
                self.put(d)?;
            }
            Peek { dst, src, index }
            | Index {
                dst, src, index, ..
            } => {
                self.take(index)?;
                if matches!(op, Index { copy: false, .. }) {
                    self.take(src)?;
                } else {
                    self.require(src)?;
                }
                self.put(dst)?;
            }
            Drop(r) => *self.0.get_mut(r).ok_or("V001")? = EMPTY,
            Record(d, ref fields) => {
                for (_, r) in fields {
                    self.take(*r)?;
                }
                self.put(d)?;
            }
            Unpack(r, ref fields) => {
                self.take(r)?;
                for &d in fields {
                    self.put(d)?;
                }
            }
            Array(d, ref regs) => {
                for &r in regs {
                    self.take(r)?;
                }
                self.put(d)?;
            }
            Compare(d, a, _, b) => {
                for r in [a, b].into_iter().flatten() {
                    self.take(r)?;
                }
                self.put(d)?;
            }
            Pair(d, a, b) | Equal(d, a, b, _) => {
                self.take(a)?;
                self.take(b)?;
                self.put(d)?;
            }
            Split(a, b, r) => {
                self.take(r)?;
                self.put(a)?;
                self.put(b)?;
            }
            Jump(_) => (),
            Unless(r, _) | Return(r) => {
                self.take(r)?;
            }
            Next(d, r, _) => {
                self.require(r)?;
                self.put(d)?;
            }
            FoldNext {
                item,
                list,
                accumulator,
                current,
                ..
            } => {
                self.require(list)?;
                self.take(accumulator)?;
                self.put(item)?;
                self.put(current)?;
            }
            Test(r, ..) => self.require(r)?,
            Wrap(d, ref tag, r) => {
                if let Some(r) = r {
                    self.take(r)?;
                }
                self.put(d)?;
                if *tag == Tag::Err {
                    self.0[d] = ERROR;
                }
            }
            Call(d, ref requests) => {
                for request in requests {
                    match *request {
                        Request::File(_) | Request::Ls(_) | Request::Duplicates(_) => (),
                        Request::ReadAt(file, line, count) => {
                            self.take(file)?;
                            self.take(line)?;
                            self.take(count)?;
                        }
                        Request::Find(r)
                        | Request::FindBounded(r, _)
                        | Request::Grep(r)
                        | Request::GrepAll(r)
                        | Request::Lookup(r) => {
                            self.take(r)?;
                        }
                        Request::GrepIn(a, b)
                        | Request::GrepAllIn(a, b)
                        | Request::LookupIn(a, b)
                        | Request::ReadNext(a, b)
                        | Request::Read(a, b) => {
                            self.take(a)?;
                            self.take(b)?;
                        }
                    }
                }
                self.put(d)?;
            }
            Push(d, r) | Append(d, r, _) => {
                if let Append(_, _, Some(flag)) = *op {
                    self.take(flag)?;
                }
                self.require(d)?;
                self.take(r)?;
            }
        }
        Ok(())
    }
}

pub(in crate::guest) fn ownership(
    code: &[Op],
    must_handle: &[bool],
) -> Result<(), (usize, &'static str)> {
    analyze(code, must_handle, &mut [], &mut [])
}

// Only VM startup needs the reverse graph. A read before the next definition
// needs the old register value, including reads on subsequent loop iterations.
pub(super) fn drops(code: &[Op], must_handle: &[bool]) -> Option<Vec<Mask>> {
    let mut access: Vec<_> = code.iter().map(|_| Access::default()).collect();
    let mut predecessors = vec![Vec::new(); code.len()];
    analyze(code, must_handle, &mut access, &mut predecessors).ok()?;
    let mut live: Vec<_> = access.iter().map(|a| a.read).collect();
    let mut work: VecDeque<_> = (0..code.len()).rev().collect();
    let mut queued = vec![true; code.len()];
    while let Some(pc) = work.pop_front() {
        queued[pc] = false;
        let needs = live[pc];
        for &prev in &predecessors[pc] {
            let mut changed = false;
            for ((word, wanted), written) in live[prev]
                .0
                .iter_mut()
                .zip(needs.0)
                .zip(access[prev].written.0)
            {
                let added = wanted & !written & !*word;
                changed |= added != 0;
                *word |= added;
            }
            if changed && !queued[prev] {
                queued[prev] = true;
                work.push_back(prev);
            }
        }
    }
    // Apply the cleanup at the selected destination. At a merge, clearing
    // a slot already consumed on a different incoming edge is a no-op.
    let mut drops = vec![Mask::default(); code.len()];
    for (pc, parents) in predecessors.iter().enumerate() {
        for &prev in parents {
            for (i, word) in drops[pc].0.iter_mut().enumerate() {
                let available = live[prev].0[i] | access[prev].written.0[i];
                *word |= available & !live[pc].0[i];
            }
        }
    }
    Some(drops)
}

fn analyze(
    code: &[Op],
    must_handle: &[bool],
    access: &mut [Access],
    predecessors: &mut [Vec<usize>],
) -> Result<(), (usize, &'static str)> {
    let mut work = VecDeque::from([0]);
    let mut incoming = vec![None; code.len()];
    let mut visited = vec![false; access.len()];
    *incoming.first_mut().ok_or((0, "V001"))? = Some(vec![EMPTY; must_handle.len()]);
    while let Some(pc) = work.pop_front() {
        let op = &code[pc];
        let first = !access.is_empty() && !std::mem::replace(&mut visited[pc], true);
        let mut slots = Slots(
            incoming[pc].clone().ok_or((pc, "V001"))?,
            access.get_mut(pc),
        );
        let mut edge = |target: usize, state: &Slots| -> Result<(), (usize, &'static str)> {
            let entry = incoming.get_mut(target).ok_or((pc, "V001"))?;
            if first {
                predecessors[target].push(pc);
            }
            if let Some(old) = entry {
                let mut changed = false;
                for (dst, src) in old.iter_mut().zip(&state.0) {
                    changed |= *dst | *src != *dst;
                    *dst |= *src;
                }
                if !changed {
                    return Ok(());
                }
            } else {
                *entry = Some(state.0.clone());
            }
            work.push_back(target);
            Ok(())
        };
        match op {
            Op::Next(_, _, fail) | Op::FoldNext { exit: fail, .. } | Op::Test(_, _, _, fail) => {
                edge(*fail, &slots)?
            }
            // Unwrap is dominated by a successful whole-pattern Test.
            Op::Unwrap(_, _, _, fail) if *fail >= code.len() => return Err((pc, "V001")),
            _ => {}
        }
        if let Op::Drop(r)
        | Op::Index {
            src: r,
            copy: false,
            ..
        } = *op
            && must_handle.get(r) == Some(&true)
            && slots.0[r] & OWNED != 0
        {
            return Err((pc, "T003"));
        }
        // Like a failed Try, a definite Err may terminate while other
        // receipts are pending. A join with any success path still owes them.
        let failed = matches!(op, Op::Return(r) if slots.0.get(*r) == Some(&ERROR));
        slots.step(op).map_err(|code| (pc, code))?;
        if !failed
            && matches!(op, Op::Return(_))
            && must_handle
                .iter()
                .zip(&slots.0)
                .any(|(&must, &slot)| must && slot & OWNED != 0)
        {
            return Err((pc, "T003"));
        }
        match op {
            Op::Return(_) => {}
            Op::Jump(target) => edge(*target, &slots)?,
            Op::Unless(_, target) => {
                edge(*target, &slots)?;
                edge(pc + 1, &slots)?;
            }
            _ => edge(pc + 1, &slots)?,
        }
    }
    Ok(())
}
