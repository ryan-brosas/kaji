//! The incoming state is a union of possible vacancy and possible ownership.
//! A read requires definite ownership, a write requires definite vacancy.
//! Re-enqueue changed headers until every back edge agrees.
use super::{Op, Reg, Request};
use std::collections::VecDeque;

const EMPTY: u8 = 1;
const OWNED: u8 = 2;

struct Slots(Vec<u8>);

impl Slots {
    fn require(&self, reg: Reg) -> Result<(), &'static str> {
        if self.0.get(reg) == Some(&OWNED) {
            Ok(())
        } else {
            Err("T004")
        }
    }
    fn take(&mut self, reg: Reg) -> Result<(), &'static str> {
        self.require(reg)?;
        self.0[reg] = EMPTY;
        Ok(())
    }
    fn put(&mut self, reg: Reg) -> Result<(), &'static str> {
        if self.0.get(reg) != Some(&EMPTY) {
            return Err("V001");
        }
        self.0[reg] = OWNED;
        Ok(())
    }
    fn step(&mut self, op: &Op) -> Result<(), &'static str> {
        use Op::*;
        match *op {
            Text(d, _) | Payload(d, _) | Int(d, _) | Bool(d, _) | Unit(d) | Collector(d, _) => {
                self.put(d)?
            }
            Move(d, r) | Try(d, r) | Unwrap(d, r, _, _) | Transform(d, r, _) => {
                self.take(r)?;
                self.put(d)?;
            }
            Require(ref regs) => {
                for &r in regs {
                    self.require(r)?;
                }
            }
            Copy(d, r) | Line(d, r) | IsEmpty(d, r) => {
                self.require(r)?;
                self.put(d)?;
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
            Unless(r, _) | Return(r) => self.take(r)?,
            Next(d, r, _) => {
                self.require(r)?;
                self.put(d)?;
            }
            Test(r, ..) => self.require(r)?,
            Wrap(d, _, r) => {
                if let Some(r) = r {
                    self.take(r)?;
                }
                self.put(d)?;
            }
            Call(d, ref requests) => {
                for request in requests {
                    match *request {
                        Request::File(_) => (),
                        Request::ReadAt(file, line, count) => {
                            self.take(file)?;
                            self.take(line)?;
                            self.take(count)?;
                        }
                        Request::Find(r) | Request::Grep(r) | Request::Lookup(r) => self.take(r)?,
                        Request::GrepIn(a, b) | Request::LookupIn(a, b) | Request::Read(a, b) => {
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
    let mut work = VecDeque::from([0]);
    let mut incoming = vec![None; code.len()];
    *incoming.first_mut().ok_or((0, "V001"))? = Some(vec![EMPTY; must_handle.len()]);
    while let Some(pc) = work.pop_front() {
        let op = &code[pc];
        let mut slots = Slots(incoming[pc].clone().ok_or((pc, "V001"))?);
        let mut edge = |target: usize, state: &Slots| -> Result<(), (usize, &'static str)> {
            let entry = incoming.get_mut(target).ok_or((pc, "V001"))?;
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
            Op::Next(_, _, fail) | Op::Test(_, _, _, fail) => edge(*fail, &slots)?,
            // Unwrap is dominated by a successful whole-pattern Test.
            Op::Unwrap(_, _, _, fail) if *fail >= code.len() => return Err((pc, "V001")),
            _ => {}
        }
        if let Op::Drop(r) = *op
            && must_handle.get(r) == Some(&true)
            && slots.0[r] & OWNED != 0
        {
            return Err((pc, "T003"));
        }
        slots.step(op).map_err(|code| (pc, code))?;
        if matches!(op, Op::Return(_))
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
