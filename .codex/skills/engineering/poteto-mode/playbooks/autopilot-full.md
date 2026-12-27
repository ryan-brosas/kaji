### Autopilot full

1. Scope the queue to named changes. Set an end condition and budget. Record which actions, including merges, are authorized. Stop on cancellation.
2. Assign one owner per PR. The main session keeps ownership unless delegation is authorized. Isolate independent writers and serialize shared paths. Workers report evidence to main.
3. Track each base, head, dependency and active check. Prefer independent branches when work is disjoint. Reconcile open PRs before creating any.
4. Verify behavior, diff and required checks on the intended base. Recheck after head or base changes. Report blocked items without advancing their dependents.
5. Stop at verified unless the user authorized landing the specific change. Only main may merge. Recheck approval, current head and branch rules immediately beforehand. Verify the actual merge before advancing. Do not bypass gates.
6. Report each outcome and outstanding blocker. On interruption leave a fleet-run handoff. Never retry an uncertain write without checking state.
