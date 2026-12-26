//! Prove a single dispatch decision over host-supplied facts.
use gdp_wired::prelude::*;

gdp_rule! {
    crate = ::gdp_wired::ir;
    pub rule Admit {
        inputs { granted: Bool, cancelled: Bool, spent: Nat, limit: Nat }
        state {}
        flags {
            allow = granted && !cancelled && spent < limit;
            wrong = granted && !cancelled && spent <= limit;
        }
        step {}
        step_law denied("revoked or cancelled calls cannot start") {
            then { (granted && !cancelled) || !flag::allow }
        }
        step_law bounded("an admitted call fits before increment") {
            then { !flag::allow || spent + 1 <= limit }
        }
        step_law available("an eligible call is admitted") {
            then { !granted || cancelled || spent >= limit || flag::allow }
        }
    }
}

fn main() {
    let mut machine = Admit::machine();
    let laws = Admit::step_laws();
    assert_eq!(laws.len(), 3);
    let verdict = prove_steps(&machine, &[], &laws);
    assert!(
        verdict.proven && verdict.checked && verdict.assumes.is_empty(),
        "{verdict:?}"
    );
    println!("Checked all three admission laws without assumptions.");
    let flags = machine.step.flags.as_mut().unwrap();
    flags.insert("allow".into(), flags["wrong"].clone());
    let mutant = prove_steps(&machine, &[], &laws);
    assert!(
        !mutant.proven && mutant.stuck.as_deref() == Some("sat"),
        "{mutant:?}"
    );
    println!("Rejected the off-by-one mutation with a counterexample.");
}
