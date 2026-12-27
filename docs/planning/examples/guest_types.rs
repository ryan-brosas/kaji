//! Trusted constraints for the proposed guest type checker, independent of syn.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ty {
    Var(usize),
    App(&'static str, Vec<Ty>),
}
fn atom(id: &'static str) -> Ty {
    Ty::App(id, vec![])
}
fn app(id: &'static str, t: Ty) -> Ty {
    Ty::App(id, vec![t])
}

type Check<T> = Result<T, &'static str>;

#[derive(Default)]
struct Inference(Vec<Option<Ty>>);

impl Inference {
    fn fresh(&mut self) -> Ty {
        self.0.push(None);
        Ty::Var(self.0.len() - 1)
    }

    fn resolve(&self, t: &Ty) -> Ty {
        match t {
            Ty::Var(i) => match &self.0[*i] {
                Some(bound) => self.resolve(bound),
                None => t.clone(),
            },
            Ty::App(id, args) => Ty::App(id, args.iter().map(|t| self.resolve(t)).collect()),
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> Check<()> {
        let (a, b) = (self.resolve(a), self.resolve(b));
        if a == b {
            return Ok(());
        }
        match (a, b) {
            (Ty::Var(i), t) | (t, Ty::Var(i)) => {
                if mentions(&t, Some(i)) {
                    return Err("infinite type");
                }
                self.0[i] = Some(t);
                Ok(())
            }
            (Ty::App(a, x), Ty::App(b, y)) if a == b && x.len() == y.len() => {
                for (l, r) in x.iter().zip(&y) {
                    self.unify(l, r)?;
                }
                Ok(())
            }
            _ => Err("type mismatch"),
        }
    }

    fn finish(&self, t: &Ty) -> Check<Ty> {
        let t = self.resolve(t);
        if mentions(&t, None) {
            Err("ambiguous")
        } else {
            Ok(t)
        }
    }

    // Instantiate fn wrap<T>(value: T) -> Tagged<T> at one call site.
    fn wrap(&mut self) -> (Ty, Ty) {
        let t = self.fresh();
        (t.clone(), app("Tagged", t))
    }
}

fn mentions(t: &Ty, which: Option<usize>) -> bool {
    match t {
        Ty::Var(i) => which.is_none_or(|j| j == *i),
        Ty::App(_, args) => args.iter().any(|x| mentions(x, which)),
    }
}

#[test]
fn push_constrains_collector_through_a_generic_return() -> Check<()> {
    let mut types = Inference::default();
    let element = types.fresh();
    let out = app("Collector", element.clone());
    let (input, result) = types.wrap();
    types.unify(&element, &result)?;
    types.unify(&input, &atom("Hit"))?;
    assert_eq!(
        types.finish(&out)?,
        app("Collector", app("Tagged", atom("Hit")))
    );
    let (other, second) = types.wrap();
    types.unify(&other, &atom("Page"))?;
    assert_eq!(types.finish(&second)?, app("Tagged", atom("Page")));
    assert_eq!(types.unify(&element, &second), Err("type mismatch"));
    Ok(())
}

#[test]
fn expected_type_flows_into_none() -> Check<()> {
    let mut types = Inference::default();
    let t = types.fresh();
    let none = app("Option", t.clone());
    assert_eq!(types.finish(&none), Err("ambiguous"));
    types.unify(&none, &app("Option", atom("Hit")))?;
    assert_eq!(types.finish(&t)?, atom("Hit"));
    Ok(())
}

#[test]
fn reject_indirect_infinite_types() -> Check<()> {
    let mut types = Inference::default();
    let a = types.fresh();
    let b = types.fresh();
    types.unify(&a, &b)?;
    assert_eq!(types.unify(&b, &app("List", a)), Err("infinite type"));
    Ok(())
}

#[test]
fn same_payload_does_not_erase_nominal_identity() {
    let a = app("local::Tagged", atom("Hit"));
    let b = app("sdk::Tagged", atom("Hit"));
    assert_eq!(Inference::default().unify(&a, &b), Err("type mismatch"));
}

// Already resolved, non-Copy places. A path is a local followed by field IDs.
type Place = &'static [u16];
fn overlaps(a: Place, b: Place) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Access {
    Read,
    Mutate,
    Consume,
}

#[derive(Default)]
struct Flow {
    moved: Vec<Place>,
    loans: BTreeMap<u16, (Place, Access)>,
}
impl Flow {
    fn use_place(&mut self, p: Place, access: Access) -> Check<()> {
        if self.moved.iter().any(|q| overlaps(p, q)) {
            return Err("moved");
        }
        if self
            .loans
            .values()
            .any(|(q, k)| overlaps(p, q) && (*k != Access::Read || access != Access::Read))
        {
            return Err("loan conflict");
        }
        if access == Access::Consume {
            self.moved.push(p)
        }
        Ok(())
    }
    fn borrow(&mut self, id: u16, p: Place, exclusive: bool) -> Check<()> {
        if self.loans.contains_key(&id) {
            return Err("duplicate loan");
        }
        let k = if exclusive {
            Access::Mutate
        } else {
            Access::Read
        };
        self.use_place(p, k)?;
        self.loans.insert(id, (p, k));
        Ok(())
    }
    fn suspend(&self) -> Check<()> {
        if self.loans.is_empty() {
            Ok(())
        } else {
            Err("live loan")
        }
    }
}

#[test]
fn field_move_preserves_sibling_but_invalidates_parent() -> Check<()> {
    let mut flow = Flow::default();
    flow.borrow(1, &[0, 1], false)?;
    flow.use_place(&[0, 0], Access::Consume)?;
    assert_eq!(flow.use_place(&[0], Access::Read), Err("moved"));
    flow.use_place(&[0, 1], Access::Read)
}

#[test]
fn ending_one_alias_does_not_release_the_other() -> Check<()> {
    let mut flow = Flow::default();
    flow.borrow(1, &[2], false)?;
    flow.borrow(2, &[2], false)?;
    flow.loans.remove(&1);
    assert_eq!(flow.borrow(3, &[2, 0], true), Err("loan conflict"));
    assert_eq!(flow.suspend(), Err("live loan"));
    flow.loans.remove(&2);
    flow.borrow(3, &[2, 0], true)?;
    assert_eq!(flow.use_place(&[2], Access::Consume), Err("loan conflict"));
    flow.loans.remove(&3);
    flow.suspend()
}

#[test]
fn repeated_callback_rejects_consumed_capture() {
    // Order by the strongest access the callback body makes to any capture.
    let admissible = |uses: &[Access]| uses.iter().all(|k| *k <= Access::Mutate);
    assert!(admissible(&[Access::Read, Access::Mutate]));
    assert!(!admissible(&[Access::Read, Access::Consume]));
}
