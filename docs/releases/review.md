# Run a named local reviewer

The [inspect build](inspect.md) can run a named, checked [saved program](program.md)
and keep one report across restarts. The operator owns a trusted catalog
outside the project. A reviewer has read-only file grants. It gets no model,
shell, client credentials or network access.

From an empty workspace, try this example with Kaji on PATH.

```sh
private=$(mktemp -d)
mkdir "$private/catalog"
printf '%s\n' 'fn load() {}' > lib.rs
printf '%s\n' 'fn save() {}' > other.rs
cat > "$private/catalog/load.kaji" <<'PROGRAM'
{
    let hit = kaji.grep("fn load(").await?;
    Ok(kaji.read(hit, 1).await?)
}
PROGRAM
dir="$private/review"
kaji review start "$dir" "$private/catalog" load --file lib.rs --file other.rs
kaji review show "$dir"
```

Use the latest JSON `digest` in place of DIGEST for each action.

- `kaji review steer "$dir" DIGEST --file lib.rs` narrows the assignment.
  Omitting a file revokes it for the rest of this review.
- `kaji review run "$dir" DIGEST` checks the pinned reviewer and file
  revisions, runs the program and commits its result, usage and attribution.
  Repeating the same request after a lost reply returns the same report.
  A guest error is a report too. Check `view.outcome.result` for `Ok` or `Err`.
- `kaji review cancel "$dir" DIGEST` closes a pending assignment.
  A reported or cancelled review is final.

A changed input or removed program prevents fresh execution. A file can
change between checks. The runner compares revisions before and after a
read and verifies each returned span. It does not lock the source tree.
Use an immutable checkout when exact snapshot isolation is required.

The private journal holds path and revision history, plus the program's
returned value. Protect it like the original source. `show` retrieves that
history even if the program is later removed. A crash before commit may
require repeating local reads. The journal admits only one committed
report. A remote SSH reviewer needs separate host qualification.
