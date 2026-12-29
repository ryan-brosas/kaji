//! The VM never invokes a tool. Its caller commits the whole waiting frame
//! and intent set before dispatching any lane, then journals each settlement.
#[cfg(test)]
mod tests;
mod values;

use super::ir::{Image, MAX_OWNED, Mask, Op, PageField, Reg, Tag};
use crate::actions::Page;
use crate::inspector::Duplicates;
use serde::{Deserialize, Serialize};
use values::Value;

const QUANTUM: usize = 64;
const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;
type Check<T> = Result<T, &'static str>;
type Receipt = Result<Page, String>;
type StoredReceipt = Result<Success, String>;
type Output = Result<serde_json::Value, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Success {
    Page(Page),
    Duplicates(Duplicates),
}

pub(crate) fn validate_import_query(query: &str) -> Check<()> {
    if query.len() > 128
        || query.trim().is_empty()
        || !crate::actions::valid("grep", &serde_json::json!({"query":query}).to_string())
    {
        return Err("invalid_import_query");
    }
    Ok(())
}

/// One compact JSON array. Eight 128-byte strings still fit in 8 KiB
/// even if every byte needs a six-byte escape.
pub(crate) fn import_list(query: &str) -> Check<Vec<String>> {
    let invalid = "invalid_import_list";
    if query.len() > 8192 {
        return Err(invalid);
    }
    let items: Vec<String> = serde_json::from_str(query).map_err(|_| invalid)?;
    if items.len() > super::ir::IMPORT_LIST_LIMIT
        || serde_json::to_string(&items).map_err(|_| invalid)? != query
    {
        return Err(invalid);
    }
    for item in &items {
        validate_import_query(item)?;
    }
    Ok(items)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub(crate) ordinal: u32,
    pub(crate) name: String,
    pub(crate) arguments: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Yield,
    Waiting(Vec<Intent>),
    ImportQuery,
    Complete(Output),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Vm {
    version: u8,
    // Derived from the verified image. Never trust or persist a caller's map.
    #[serde(skip)]
    drops: std::sync::Arc<[Mask]>,
    image: [u8; 32],
    scope: String,
    pc: usize,
    fuel: usize,
    bytes_left: usize,
    limit: u32,
    registers: Vec<Option<Value>>,
    pending: Vec<Intent>,
    receipts: Vec<Option<StoredReceipt>>,
    terminal: Option<Output>,
    // Only conversion of a typed report in the final value sets this.
    // Waiting frames have no output yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) returned_report: bool,
}

// Only a frame created by this VM can carry an in-memory continuation.
// Clones share one immutable snapshot. The journal still stores only the
// canonical bytes, so every decoded frame must pass full replay validation.
#[derive(Debug, Clone)]
pub(super) struct Frame(std::sync::Arc<Snapshot>);

#[derive(Debug)]
struct Snapshot {
    bytes: Vec<u8>,
    live: Option<Vm>,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.0.bytes == other.0.bytes
    }
}

impl Serialize for Frame {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.bytes.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Frame {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let bytes = Vec::deserialize(decoder)?;
        Ok(Self(Snapshot { bytes, live: None }.into()))
    }
}

impl Frame {
    pub(super) fn resume(
        &self,
        image: &Image,
        scope: &str,
        cancelled: impl FnMut() -> bool,
    ) -> Check<Vm> {
        let Some(vm) = &self.0.live else {
            return Vm::restore(image, scope, &self.0.bytes, cancelled);
        };
        if vm.scope != scope || vm.image != fingerprint(image)? {
            return Err("stale_frame");
        }
        Ok(vm.clone())
    }
}

// Include the actual bytecode as well as the source and catalog digest.
// This catches changes made after the image passed the compiler's verifier.
fn fingerprint(image: &Image) -> Check<[u8; 32]> {
    let bytes = serde_json::to_vec(image).map_err(|_| "invalid_image")?;
    Ok(*blake3::hash(&bytes).as_bytes())
}

impl Vm {
    pub(crate) fn new(image: &Image, scope: &str, remaining: u32) -> Check<Self> {
        Self::start(image, scope, remaining, fingerprint(image)?, 2)
    }

    fn start(
        image: &Image,
        scope: &str,
        remaining: u32,
        digest: [u8; 32],
        version: u8,
    ) -> Check<Self> {
        if scope.is_empty() || scope.len() > 1024 {
            return Err("invalid_image");
        }
        // V1 replay must reproduce every register, even after its last use.
        let drops = match version {
            1 if image.verify() => Vec::new(),
            2 => image.register_drops().ok_or("invalid_image")?,
            _ => return Err("invalid_image"),
        };
        if remaining > 32
            || image.cost.children > remaining as usize
            || image.cost.parallel > 2
            || image.cost.fuel > 100_000
        {
            return Err("guest_budget");
        }
        Ok(Self {
            version,
            drops: drops.into(),
            image: digest,
            scope: scope.to_owned(),
            pc: 0,
            fuel: image.cost.fuel,
            bytes_left: MAX_OWNED,
            limit: remaining,
            registers: vec![None; image.must_handle.len()],
            pending: Vec::new(),
            receipts: Vec::new(),
            terminal: None,
            returned_report: false,
        })
    }

    pub(crate) fn charged(&self) -> u32 {
        self.receipts.len() as u32
    }

    pub(super) fn unsettled(&self) -> impl Iterator<Item = &Intent> {
        self.pending
            .iter()
            .filter(|i| self.receipts[i.ordinal as usize].is_none())
    }

    /// The VM charges at intent creation. The dispatcher charges the entire
    /// group at launch, even if an owner stop interrupts every lane.
    pub(super) fn dispatch_state(&self, settled: Option<u32>, reserved: bool) -> Check<u32> {
        let remaining = self.limit - self.charged();
        match settled {
            None if !self.pending.is_empty() && self.unsettled().count() == self.pending.len() => {
                Ok(if reserved {
                    remaining
                } else {
                    remaining + self.pending.len() as u32
                })
            }
            Some(ordinal)
                if self.pending.iter().any(|i| {
                    i.ordinal == ordinal && self.receipts[i.ordinal as usize].is_some()
                }) =>
            {
                if reserved != self.unsettled().next().is_some() {
                    return Err("guest_ledger_mismatch");
                }
                Ok(remaining)
            }
            _ => Err("guest_intent_mismatch"),
        }
    }

    pub(crate) fn pages(&self) -> impl Iterator<Item = &Page> {
        self.receipts.iter().flatten().filter_map(|r| match r {
            Ok(Success::Page(page)) => Some(page),
            _ => None,
        })
    }

    pub(super) fn snapshot(&self) -> Check<Frame> {
        Ok(Frame(
            Snapshot {
                bytes: self.save()?,
                live: Some(self.clone()),
            }
            .into(),
        ))
    }

    pub(crate) fn save(&self) -> Check<Vec<u8>> {
        let mut bytes = serde_json::to_vec(self).map_err(|_| "invalid_frame")?;
        if bytes.len() > MAX_FRAME {
            return Err("frame_limit");
        }
        bytes.extend_from_slice(blake3::hash(&bytes).as_bytes());
        Ok(bytes)
    }

    /// Re-execute only pure transitions using recorded receipts. Comparing the
    /// canonical state checks register provenance, outstanding lanes, program
    /// counter and fuel together without giving the loader an I/O capability.
    pub(crate) fn restore(
        image: &Image,
        scope: &str,
        frame: &[u8],
        mut cancelled: impl FnMut() -> bool,
    ) -> Check<Self> {
        // Imported text is scoped to one in-process run. It has no durable
        // receipt from which a new process could reconstruct the query.
        if image.profile().imports() {
            return Err("import_not_replayable");
        }
        if !(32..=MAX_FRAME + 32).contains(&frame.len()) {
            return Err("frame_limit");
        }
        let (bytes, sum) = frame.split_at(frame.len() - 32);
        if blake3::hash(bytes).as_bytes() != sum {
            return Err("invalid_frame");
        }
        let mut saved: Self = serde_json::from_slice(bytes).map_err(|_| "invalid_frame")?;
        if !matches!(saved.version, 1 | 2)
            || saved.image != fingerprint(image)?
            || saved.scope != scope
            || saved.receipts.len() > 32
        {
            return Err("stale_frame");
        }
        // The image stays immutably borrowed throughout this replay. Its
        // fingerprint was checked above, including all bytecode and origins.
        let mut vm = Self::start(image, scope, saved.limit, saved.image, saved.version)?;
        saved.drops = vm.drops.clone();
        loop {
            if cancelled() {
                return Err("guest_cancelled");
            }
            if vm.fuel == saved.fuel && vm == saved {
                return Ok(vm);
            }
            if vm.fuel < saved.fuel || vm.terminal.is_some() {
                return Err("invalid_frame");
            }
            if let Step::Waiting(intents) = vm.step(image)? {
                for intent in intents {
                    if let Some(Some(receipt)) = saved.receipts.get(intent.ordinal as usize) {
                        vm.record(intent.ordinal, receipt.clone())?;
                    }
                }
                if vm.unsettled().next().is_some() && vm != saved {
                    return Err("invalid_frame");
                }
            }
        }
    }

    pub(crate) fn settle(&mut self, ordinal: u32, outcome: Receipt) -> Check<()> {
        self.record(ordinal, outcome.map(Success::Page))
    }

    pub(crate) fn settle_duplicates(&mut self, ordinal: u32, report: Duplicates) -> Check<()> {
        self.record(ordinal, Ok(Success::Duplicates(report)))
    }

    fn record(&mut self, ordinal: u32, outcome: StoredReceipt) -> Check<()> {
        let slot = self
            .receipts
            .get_mut(ordinal as usize)
            .ok_or("unknown_child")?;
        if let Some(prior) = slot {
            return if *prior == outcome {
                Ok(())
            } else {
                Err("receipt_conflict")
            };
        }
        let intent = self
            .pending
            .iter()
            .find(|i| i.ordinal == ordinal)
            .ok_or("unknown_child")?;
        match &outcome {
            Ok(Success::Page(_)) if intent.name == "duplicates" => {
                return Err("invalid_receipt");
            }
            Ok(Success::Duplicates(report))
                if intent.name != "duplicates" || !report.matches(&intent.arguments) =>
            {
                return Err("invalid_receipt");
            }
            Ok(Success::Page(page))
                if page.items.len() > 32 || page.text.as_ref().is_some_and(|t| t.len() > 8192) =>
            {
                return Err("page_limit");
            }
            Err(code) if code.len() > 256 => return Err("diagnostic_limit"),
            _ => {}
        }
        // Charge retained receipts once, independently of the instruction
        // budget. Repeated delivery of the same receipt returns above.
        let size = serde_json::to_vec(&outcome)
            .map_err(|_| "invalid_receipt")?
            .len();
        self.bytes_left = self.bytes_left.checked_sub(size).ok_or("memory_limit")?;
        *slot = Some(outcome);
        Ok(())
    }

    fn take(&mut self, r: Reg) -> Check<Value> {
        self.registers
            .get_mut(r)
            .and_then(Option::take)
            .ok_or("invalid_move")
    }

    fn comparison_operand(&mut self, operand: Option<Reg>) -> Check<u64> {
        let Some(reg) = operand else { return Ok(0) };
        match self.take(reg)? {
            Value::Int(n) => Ok(n),
            _ => Err("expected_integer"),
        }
    }

    fn get(&self, r: Reg) -> Check<&Value> {
        self.registers
            .get(r)
            .and_then(Option::as_ref)
            .ok_or("missing_value")
    }

    fn put(&mut self, r: Reg, value: Value) -> Check<()> {
        let slot = self.registers.get_mut(r).ok_or("invalid_register")?;
        if slot.is_some() {
            return Err("occupied_register");
        }
        *slot = Some(value);
        Ok(())
    }

    fn complete(&mut self, result: Value) -> Check<Step> {
        let output = match result {
            Value::Tagged(Tag::Ok, Some(value)) => Ok(value.output(&mut self.returned_report)?),
            Value::Tagged(Tag::Err, Some(value)) => Err(value.text()?),
            _ => return Err("invalid_return"),
        };
        if serde_json::to_vec(&output)
            .map_err(|_| "invalid_output")?
            .len()
            > MAX_OUTPUT
        {
            return Err("output_limit");
        }
        if self.version == 2 {
            self.registers.fill(None);
        }
        self.terminal = Some(output.clone());
        Ok(Step::Complete(output))
    }

    pub(crate) fn run(&mut self, image: &Image) -> Check<Step> {
        if self.image != fingerprint(image)? {
            return Err("stale_image");
        }
        self.step(image)
    }

    pub(super) fn accept_query(&mut self, image: &Image, query: String) -> Check<()> {
        let (dst, value) = match image.code.get(self.pc) {
            Some(Op::ImportQuery(dst)) => {
                validate_import_query(&query)?;
                (*dst, Value::Text(query))
            }
            Some(Op::ImportList(dst)) => {
                let items = import_list(&query)?;
                (
                    *dst,
                    Value::List(items.into_iter().map(Value::Text).collect()),
                )
            }
            _ => return Err("unexpected_import"),
        };
        self.put(dst, Value::wrap(Tag::Ok, value))?;
        self.pc += 1;
        Ok(())
    }

    fn step(&mut self, image: &Image) -> Check<Step> {
        if let Some(output) = &self.terminal {
            return Ok(Step::Complete(output.clone()));
        }
        if !self.pending.is_empty() {
            let missing: Vec<_> = self.unsettled().cloned().collect();
            if !missing.is_empty() {
                return Ok(Step::Waiting(missing));
            }
            let Some(Op::Call(dst, requests)) = image.code.get(self.pc) else {
                return Err("invalid_pc");
            };
            let mut results = Vec::new();
            for (request, intent) in requests.iter().zip(&self.pending) {
                let receipt = self.receipts[intent.ordinal as usize]
                    .as_ref()
                    .ok_or("missing_receipt")?;
                results.push(Value::project(request, receipt));
            }
            let value = if results.len() == 1 {
                results.pop().ok_or("missing_receipt")?
            } else {
                Value::wrap(Tag::Ok, Value::List(results.into()))
            };
            self.put(*dst, value)?;
            self.pending.clear();
            self.pc += 1;
        }
        self.execute(image)
    }

    fn enter(&mut self) -> Check<()> {
        if self.version == 2 {
            self.drops
                .get(self.pc)
                .ok_or("invalid_pc")?
                .clear(&mut self.registers);
        }
        Ok(())
    }

    fn execute(&mut self, image: &Image) -> Check<Step> {
        use Op::*;
        for _ in 0..QUANTUM {
            self.enter()?;
            self.fuel = self.fuel.checked_sub(1).ok_or("fuel_exhausted")?;
            let op = image.code.get(self.pc).ok_or("invalid_pc")?;
            self.bytes_left = self
                .bytes_left
                .checked_sub(op.constant_bytes(&image.payloads))
                .ok_or("memory_limit")?;
            let mut next = self.pc + 1;
            let (dst, value) = match *op {
                Text(dst, ref text) => (dst, Value::Text(text.clone())),
                ImportQuery(_) | ImportList(_) => return Ok(Step::ImportQuery),
                Payload(dst, ref name) => {
                    let value = image.payloads.get(name).ok_or("missing_payload")?;
                    (dst, Value::Text(value.clone()))
                }
                Int(dst, n) => (dst, Value::Int(n)),
                Bool(dst, b) => (dst, Value::Bool(b)),
                Unit(dst) => (dst, Value::Unit),
                Move(dst, src) => (dst, self.take(src)?),
                Copy(dst, src) => (dst, self.get(src)?.copied()?),
                Peek { dst, src, index }
                | Index {
                    dst, src, index, ..
                } => {
                    let Value::Int(index) = self.take(index)? else {
                        return Err("expected_integer");
                    };
                    let index = usize::try_from(index).unwrap_or(usize::MAX);
                    let item = if matches!(op, Index { copy: false, .. }) {
                        let (Value::List(items) | Value::Collector(_, items)) = self.take(src)?
                        else {
                            return Err("expected_sequence");
                        };
                        self.fuel = self.fuel.checked_sub(items.len()).ok_or("fuel_exhausted")?;
                        items.into_iter().nth(index)
                    } else {
                        let (Value::List(items) | Value::Collector(_, items)) = self.get(src)?
                        else {
                            return Err("expected_sequence");
                        };
                        let item = items.get(index);
                        if matches!(op, Peek { .. }) {
                            item.map(Value::peek).transpose()?
                        } else {
                            item.map(Value::copied).transpose()?
                        }
                    };
                    (
                        dst,
                        match item {
                            Some(value) => Value::wrap(Tag::Some, value),
                            None => Value::Tagged(Tag::None, None),
                        },
                    )
                }
                Require(ref regs) => {
                    for &r in regs {
                        self.get(r)?;
                    }
                    self.pc = next;
                    continue;
                }
                Line(dst, src) => {
                    let line = match self.get(src)? {
                        Value::Handle(span) => span.line,
                        Value::HitLine(line) => *line,
                        _ => return Err("expected_handle"),
                    };
                    (dst, Value::Int(line as u64))
                }
                PageInfo(dst, src, field) => {
                    let Value::Page(page) = self.get(src)? else {
                        return Err("expected_page");
                    };
                    let [span] = page.items.as_slice() else {
                        return Err("invalid_read");
                    };
                    if page.complete != page.next.is_none() {
                        return Err("invalid_read");
                    }
                    let value = match field {
                        PageField::Complete => Value::Bool(page.complete),
                        PageField::Line => Value::Int(span.line as u64),
                        PageField::Start => Value::Int(span.start as u64),
                        PageField::End => Value::Int(span.end as u64),
                    };
                    (dst, value)
                }
                IsEmpty(dst, src) | Measure { dst, src, .. } => {
                    let len = match self.get(src)? {
                        Value::Text(text) => text.len(),
                        Value::TextLength(len) => *len,
                        Value::List(items) | Value::Collector(_, items) => items.len(),
                        _ => return Err("expected_sequence"),
                    };
                    if matches!(op, Measure { empty: false, .. }) {
                        (dst, Value::Int(len as u64))
                    } else {
                        (dst, Value::Bool(len == 0))
                    }
                }
                Drop(src) => {
                    self.registers
                        .get_mut(src)
                        .ok_or("invalid_register")?
                        .take();
                    self.pc = next;
                    continue;
                }
                Array(dst, ref regs) => (
                    dst,
                    Value::List(regs.iter().map(|&r| self.take(r)).collect::<Check<_>>()?),
                ),
                Record(dst, ref fields) => {
                    let mut record = Vec::with_capacity(fields.len());
                    for (name, r) in fields {
                        record.push((name.clone(), self.take(*r)?));
                    }
                    (dst, Value::Record(record))
                }
                Unpack(src, ref fields) => {
                    let Value::Record(values) = self.take(src)? else {
                        return Err("expected_record");
                    };
                    if fields.len() != values.len() {
                        return Err("invalid_record");
                    }
                    for (&dst, (_, value)) in fields.iter().zip(values) {
                        self.put(dst, value)?;
                    }
                    self.pc = next;
                    continue;
                }
                Pair(dst, a, b) => (dst, Value::Pair(Box::new((self.take(a)?, self.take(b)?)))),
                Split(a, b, src) => {
                    let Value::Pair(pair) = self.take(src)? else {
                        return Err("expected_pair");
                    };
                    self.put(a, pair.0)?;
                    (b, pair.1)
                }
                Equal(dst, a, b, negated) => {
                    (dst, Value::Bool((self.take(a)? == self.take(b)?) ^ negated))
                }
                Compare(dst, left, relation, right) => {
                    use super::ir::Relation;
                    let a = self.comparison_operand(left)?;
                    let b = self.comparison_operand(right)?;
                    let result = match relation {
                        Relation::Lt => a < b,
                        Relation::Le => a <= b,
                        Relation::Gt => a > b,
                        Relation::Ge => a >= b,
                    };
                    (dst, Value::Bool(result))
                }
                Jump(target) => {
                    self.pc = target;
                    continue;
                }
                Unless(src, target) => {
                    let Value::Bool(flag) = self.take(src)? else {
                        return Err("expected_bool");
                    };
                    self.pc = if flag { next } else { target };
                    continue;
                }
                Transform(dst, src, transform) => {
                    let mut value = self.take(src)?;
                    value.transform(transform, &mut self.fuel)?;
                    (dst, value)
                }
                Next(dst, src, exit)
                | FoldNext {
                    item: dst,
                    list: src,
                    exit,
                    ..
                } => {
                    let value = self
                        .registers
                        .get_mut(src)
                        .and_then(Option::as_mut)
                        .ok_or("missing_iterator")?;
                    let Some(item) = value.next()? else {
                        self.pc = exit;
                        continue;
                    };
                    if let FoldNext {
                        accumulator,
                        current,
                        ..
                    } = *op
                    {
                        let value = self.take(accumulator)?;
                        self.put(current, value)?;
                    }
                    (dst, item)
                }
                Try(dst, src) => match self.take(src)? {
                    Value::Tagged(Tag::Ok, Some(item)) => (dst, *item),
                    error @ Value::Tagged(Tag::Err, _) => return self.complete(error),
                    _ => return Err("expected_result"),
                },
                Wrap(dst, ref tag, src) => (
                    dst,
                    Value::Tagged(
                        tag.clone(),
                        src.map(|r| self.take(r).map(Box::new)).transpose()?,
                    ),
                ),
                Test(src, ref tags, ref literal, mismatch) => {
                    if !self.get(src)?.matches(tags, literal.as_ref()) {
                        next = mismatch;
                    }
                    self.pc = next;
                    continue;
                }
                Unwrap(dst, src, ref tag, mismatch) => {
                    if !self.get(src)?.matches(std::slice::from_ref(tag), None) {
                        self.pc = mismatch;
                        continue;
                    }
                    let Value::Tagged(_, Some(value)) = self.take(src)? else {
                        return Err("invalid_pattern");
                    };
                    (dst, *value)
                }
                Call(dst, ref requests) => {
                    if !(1..=2).contains(&requests.len())
                        || self.receipts.len() + requests.len() > self.limit as usize
                    {
                        return Err("child_limit");
                    }
                    let first = self.charged();
                    // Consume every operand even on a miss. Without a read
                    // offset the whole group fails before charging any lane.
                    let mut pending = Vec::with_capacity(requests.len());
                    for (i, req) in requests.iter().enumerate() {
                        if let Some(intent) = self.intent(first + i as u32, req)? {
                            pending.push(intent);
                        }
                    }
                    if pending.len() != requests.len() {
                        self.put(
                            dst,
                            Value::wrap(Tag::Err, Value::Text("no_continuation".into())),
                        )?;
                        self.pc = next;
                        continue;
                    }
                    self.receipts
                        .resize(self.receipts.len() + pending.len(), None);
                    self.pending = pending;
                    return Ok(Step::Waiting(self.pending.clone()));
                }
                Collector(dst, cap) if (1..=32).contains(&cap) => {
                    (dst, Value::Collector(cap, Default::default()))
                }
                Collector(..) => return Err("capacity_limit"),
                Push(dst, src) | Append(dst, src, _) => {
                    let item = self.take(src)?;
                    if let Append(_, _, Some(flag)) = *op {
                        let Value::Bool(keep) = self.take(flag)? else {
                            return Err("expected_bool");
                        };
                        if !keep {
                            self.pc = next;
                            continue;
                        }
                    }
                    let Some(Some(Value::Collector(cap, items))) = self.registers.get_mut(dst)
                    else {
                        return Err("expected_collector");
                    };
                    if items.len() >= *cap {
                        return Err("capacity_limit");
                    }
                    items.push_back(item);
                    self.pc = next;
                    continue;
                }
                Return(src) => {
                    let result = self.take(src)?;
                    return self.complete(result);
                }
            };
            self.put(dst, value)?;
            self.pc = next;
        }
        // A yield can be saved before the next instruction executes.
        self.enter()?;
        Ok(Step::Yield)
    }
}
