use super::{Fixture, PATCH, fs};
use kaji_runtime::fix::{self, Decision, Review, Step};
use std::path::Path;

const OTHER: &str = "--- a/other\n+++ b/other\n@@ -1 +1 @@\n-base\n+new\n";
const CHECK: &str =
    "assert open('answer').read().strip() != 'wrong' or open('other').read().strip() == 'new'";

fn accepted(f: &Fixture, dir: &Path, patch: &str, test: &str) -> Option<Review> {
    let argv = ["/usr/bin/python3", "-c", test].map(String::from).into();
    let plan = fix::propose(&f.root, dir, patch.into(), argv).unwrap();
    let Ok(tested) = fix::decide(dir, &plan.digest, Decision::Verify) else {
        let failed = Review::show(dir).unwrap();
        assert!(matches!(
            failed.steps().last(),
            Some(Step::Failed { reason }) if reason == "sandbox unavailable"
        ));
        assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
        return None;
    };
    Some(fix::decide(dir, &tested.digest, Decision::Accept).unwrap())
}

#[test]
fn clean_integration_binds_both_receipts_and_needs_its_own_tests() {
    let f = Fixture::new();
    let left = Path::new(&f.state);
    let right = f.root.with_file_name("second");
    let combined = f.root.with_file_name("integrated");
    let Some(a) = accepted(&f, left, PATCH, CHECK) else {
        return;
    };
    let b = accepted(&f, &right, OTHER, CHECK).unwrap();
    let second = right.to_str().unwrap();
    let child = combined.to_str().unwrap();
    let stale = f.call("integrate", &[&a.digest, second, "old", child]);
    assert!(!stale.status.success());
    assert!(!combined.exists());
    let plan = f.ok("integrate", &[&a.digest, second, &b.digest, child]);
    let proposal = &plan["steps"][0]["proposal"];
    let input = &proposal["integration"];
    assert_eq!(input["parents"][0]["digest"], a.digest);
    assert_eq!(input["parents"][1]["digest"], b.digest);
    assert_eq!(input["resolved"], false);
    let patch = proposal["patch"].as_str().unwrap();
    assert!(patch.contains("+right") && patch.contains("+new"));
    let digest = plan["digest"].as_str().unwrap();
    assert!(fix::decide(&combined, digest, Decision::Accept).is_err());
    let verified = fix::decide(&combined, digest, Decision::Verify).unwrap();
    let accepted = fix::decide(&combined, &verified.digest, Decision::Accept).unwrap();
    assert_eq!(accepted.accepted_patch().unwrap(), patch);
    f.original();
}

#[test]
fn same_line_conflict_keeps_both_patches_and_requires_explicit_resolution() {
    let f = Fixture::new();
    let left = Path::new(&f.state);
    let right = f.root.with_file_name("second");
    let combined = f.root.with_file_name("resolved");
    let Some(a) = accepted(&f, left, PATCH, CHECK) else {
        return;
    };
    let other = PATCH.replace("+right", "+different");
    let b = accepted(&f, &right, &other, CHECK).unwrap();
    let second = right.to_str().unwrap();
    let child = combined.to_str().unwrap();
    let conflict = f.call("integrate", &[&a.digest, second, &b.digest, child]);
    assert!(!conflict.status.success());
    let error = String::from_utf8_lossy(&conflict.stderr);
    assert!(error.contains("conflict") && error.contains("answer"));
    assert!(!combined.exists());

    let args = [
        a.digest.as_str(),
        second,
        &b.digest,
        child,
        "--resolve",
        &f.patch,
    ];
    for invalid in ["bad\0patch".to_owned(), PATCH.replace("-wrong", "-absent")] {
        fs::write(&f.patch, invalid).unwrap();
        assert!(!f.call("integrate", &args).status.success());
        assert!(!combined.exists());
    }

    let patch = PATCH.replace("+right", "+resolved");
    fs::write(&f.patch, &patch).unwrap();
    let plan = f.ok("integrate", &args);
    let proposal = &plan["steps"][0]["proposal"];
    assert_eq!(proposal["integration"]["resolved"], true);
    let digest = plan["digest"].as_str().unwrap();
    assert!(fix::decide(&combined, digest, Decision::Accept).is_err());
    let tested = fix::decide(&combined, digest, Decision::Verify).unwrap();
    let done = fix::decide(&combined, &tested.digest, Decision::Accept).unwrap();
    assert_eq!(done.accepted_patch().unwrap(), patch);
    assert_eq!(f.call("patch", &[]).stdout, PATCH.as_bytes());
    let original = Review::show(&right).unwrap();
    assert_eq!(original.accepted_patch().unwrap(), other);
    f.original();
}

#[test]
fn a_clean_merge_that_breaks_the_test_cannot_export() {
    let f = Fixture::new();
    let left = Path::new(&f.state);
    let right = f.root.with_file_name("second");
    let combined = f.root.with_file_name("integrated");
    let test = "assert (open('answer').read() == 'right\\n') != (open('other').read() == 'new\\n')";
    let Some(a) = accepted(&f, left, PATCH, test) else {
        return;
    };
    let b = accepted(&f, &right, OTHER, test).unwrap();
    let plan = fix::integrate((left, &a.digest), (&right, &b.digest), &combined, None).unwrap();
    assert!(fix::decide(&combined, &plan.digest, Decision::Verify).is_err());
    let failed = Review::show(&combined).unwrap();
    assert!(matches!(
        failed.steps().last(),
        Some(Step::Failed { reason }) if reason.contains("candidate test failed")
    ));
    assert!(fix::decide(&combined, &failed.digest, Decision::Accept).is_err());
    assert!(failed.accepted_patch().is_err());
    assert_eq!(Review::show(left).unwrap().digest, a.digest);
    assert_eq!(Review::show(&right).unwrap().digest, b.digest);
    f.original();
}
