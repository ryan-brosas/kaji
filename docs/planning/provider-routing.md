# Model routing, account affinity and fallback

Design proposal · [Agent loop](providers.md) · [Operator profiles](provider-runtime.md) · [Cache accounting](prompt-cache.md) · [Context](context.md)

**Choose the best eligible route for the actor.** An existing binding is useful for continuity and prefix reuse. It loses eligibility when the model, account, data policy or remaining budget no longer meets the task's requirements.

## Separate three decisions

| Decision | Owner | Example |
|---|---|---|
| Where inference may run | Route planner | Builder may use `deepseek/code` and an approved company model. Reviewer must stay on the company route |
| Which account may pay | Account pool and credential broker | Keep the authorized team account while healthy. An operator's personal account is outside this pool |
| Which context can travel | Context builder and adapter | A folded branch can carry verified excerpts. Private continuation fields remain bound to their original conversation |

Borrow session affinity, health classification and cooldowns from [DSH Multiprovider](https://github.com/monotykamary/dsh-multiprovider/blob/6ef17bf537da23ddd5054c1505e0e00341da5e43/README.md). Keep the account lease independent of a worker's execution lease. An actor can move its tools to a VPS and continue inference through the same authorized account. Replacing the inference endpoint requires a separate decision.

## Select a binding

1. Freeze actor, session branch, role, task sensitivity, profile revision, requested model, credentials policy, required modalities, tools, output reserve and remaining budget.
2. Intersect configured routes with approved origins, residency, provider retention policy, account eligibility, capabilities and any exact pin. Respect independent review requirements. Exclude unknown hard capabilities.
3. Build a dry-run context for each plausible candidate. Count the adapter's actual representation, including required continuation state, images and tool framing. If the view is too large, test a [deterministic fold](cache-compaction.md) against the same frozen branch. Discard unselected proposals. Do not rewrite the live conversation while comparing models.
4. Reserve conservatively using the uncached request, maximum allowed output and applicable write costs. A historic hit rate can inform an estimate. It cannot fund an attempt. If prices are unknown under a strict spend ceiling, require a configured upper bound or decline the candidate.
5. Honor the operator's ordering and pin. Within an equivalent tier prefer the current legal binding and healthy account, then compare expected cost and latency using observed data. Use stable route and account IDs as final tie breakers. Do not silently switch providers because a price changed.
6. Acquire capacity and budget atomically, recheck the authorization revisions and persist the chosen binding with its attempt ID. A failed reservation sends no request. Allow the driver to reconsider candidates within its original attempt and wait limits.

Store the affinity preference under project incarnation, actor, session lineage, route, model revision and account scope. Keep account generation, cooldown, outstanding leases and attempt receipts separate. Revalidate after restart. Treat an expired preference as a hint to recompute. Avoid sharing an account preference across unrelated projects or propagating it to children without their own admission.

## Retry the correct operation

Apply [the existing retry matrix](providers.md#retry-and-fallback-policy). Distinguish a retry on the same binding, an authorized account change within a route, and a provider switch. Use one bounded attempt budget across all three.

| Event | Driver response |
|---|---|
| Warm account unavailable | Wait within the configured deadline or select an explicitly eligible alternative. Recheck data and continuation scope |
| Confirmed rate limit before output | Honor the provider's delay and record the cooldown at the affected scope. Respect organization-wide limits |
| Permission denial, exhausted quota or policy refusal | Stop and surface the cause. No automatic identity or provider change |
| Truncated stream after visible content | Preserve the interrupted draft. Require the configured replacement decision and start a separate draft |
| Unknown request acceptance or billing | Reconcile the original attempt. Keep its budget held until the uncertainty is resolved |
| Context rejected before inference | Rebuild once under a smaller bound. Keep settled tools intact. Stop if mandatory content cannot fit |
| Explicit model switch during a tool batch | Queue it for the next settled boundary. Rebuild and validate before committing a new binding |

### Follow an edit through a rate limit

Builder receives edit receipt `R7` under `deepseek/code`. A follow-up inference receives a confirmed rate limit. If the delay fits, retain the binding and retry the inference after the persisted wake time. If it does not fit, the sample [operator profile](provider-runtime.md#what-an-operator-configures) has automatic switching disabled. Offer `company/review` only if its capabilities and data policy still qualify.

On an approved switch, carry the original request, corrected instructions, `R7` and authorized evidence into the new model's view. Drop incompatible private provider state. Compact locally if necessary. Keep the guest invocation and its completed edit closed. Changing the model must not invoke the edit again, even if the next cache report shows zero reads.

## Operator visibility and tests

Expose the active binding, pin, reason for a proposed change, retry time, remaining attempts, last measured cache share and verified costs. Show estimated and unknown values explicitly. Redact restricted account and route names from viewers without permission.

- Simulate two actors competing for the last account slot and budget. Exactly one reservation succeeds.
- Expire an account during backoff. A stale timer cannot launch an unauthorized request.
- Compare one warm route with a cold route that is the only eligible destination. Policy wins even if the warm route is cheaper.
- Run a branch fork, actor delegation and worker replacement. Verify independent permission checks and no private replay across account scopes.
- Repeat the `R7` scenario after a crash. Require one edit receipt, separate inference attempts, conserved budget and a visible explanation of the binding change.
