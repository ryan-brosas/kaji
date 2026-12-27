---
name: migration-rehearsal
description: Rehearse a schema or data migration in isolation.
---

Use a disposable local store and synthetic fixtures covering empty, populated and boundary rows. Record baseline counts and invariants. Run the existing migration, check old and new readers, retry safely and test rollback or restore. Compare invariants after each stage. Stop if the target or isolation is uncertain.
