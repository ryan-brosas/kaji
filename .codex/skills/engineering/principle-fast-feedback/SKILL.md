---
name: principle-fast-feedback
description: Use when the full build or CI cycle delays feedback during edits, or a passing local check misses the changed behavior.
---

# Fast feedback

Name the mistake the next edit could introduce. Choose the quickest existing check that can detect it. A type checker can catch a changed signature. A parser accepting invalid input needs a behavior check.

Qualify the check once. Run it against a known failing case and a nearby working case. Confirm the intended test ran and the failure identifies the expected difference. A setup error, empty test selection or stale build gives no signal.

Repeat the focused command while editing. Widen coverage when the change crosses a boundary or the focused result disagrees with integration. Run required project checks before claiming completion. Report the focused command and what the wider run covered.

Example — for a pagination bug, run the existing test with exactly one page and with one extra record. Confirm the extra record was previously lost. After the fix, verify the real caller fetches the second page without duplicating the first.
