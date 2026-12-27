---
name: implement-spec
description: Integrate multiple tickets in dependency order for an approved spec.
---

Read the spec and its dependency graph. Use local tickets when no tracker is configured. Identify ready work and blocking edges. Keep an integration point in the current checkout unless branch work is requested.

Complete each ready slice with [implement](../implement/SKILL.md). When authorized, assign disjoint changes to scoped_builder and send read-only questions to explorer. Pass paths and acceptance criteria. Main verifies the combined diff and runs integration checks before advancing dependents.

Stop on an unresolved prerequisite. Report completed acceptance checks, blocked tickets and the next safe step. Update a tracker, create branches or publish only within explicit scope.
