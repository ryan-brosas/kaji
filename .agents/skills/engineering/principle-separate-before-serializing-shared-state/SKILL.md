---
name: principle-separate-before-serializing-shared-state
description: "Apply when concurrent actors might write to the same file, branch, key, or state object. Eliminate the sharing first; serialize structurally only when one shared writer is a real invariant."
---

# Separate Before Serializing Shared State

When concurrent actors might write the same file, branch, key, or object, first ask whether they need one shared object or are publishing independent facts. Default to giving each actor its own file, key, branch, or state directory, and merge only where the state is read. Two workers writing their own field into one `state.json` is still shared mutation.

Only when one shared write target is a real invariant, serialize access structurally (a lockfile, a single writer, sequential phases, compare-and-swap). Instructions are not concurrency control, and "we need a lock" is a smell to check first.

### Parallel worktrees

A separate checkout leaves ports, databases and build outputs potentially shared. Trace each worker’s actual endpoints and writable paths. Use per-run temporary directories, isolated test data and OS-assigned ports where supported. Pass the bound address to the caller. Serialize only the resource that cannot be isolated.

Check two authorized local runs with distinct fixture values. Each must read its own result. Stop one and confirm the other stays healthy. Clean up only resources owned by the stopped run.
