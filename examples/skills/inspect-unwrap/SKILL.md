---
name: inspect-unwrap
description: Locate a single unwrap call in the selected Rust files for manual review.
disable-model-invocation: true
---

Check what guarantees that the value is present or the operation succeeded.
If the guarantee depends on input, look for an error path and a regression
test. A literal match can also occur in a comment or a string.

An empty result means the search found no exact match. If several matches
make the search ambiguous, start a new review with fewer files.
