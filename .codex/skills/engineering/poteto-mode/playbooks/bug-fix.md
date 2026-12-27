### Bug fix

Reproduce the failure on the affected surface. Record expected and observed results. Apply principle-fix-root-causes. Locate the first divergence and test a competing explanation if ambiguous. Use diagnosing-bugs for stubborn failures or flake-triage for intermittent ones. For HTTP 429s or shared API quotas, apply principle-rate-limits.

Change only the cause. Add a regression test when practical and rerun the original reproduction plus a nearby working case. Report before and after evidence. If reproduction is unavailable, distinguish the proposed fix from a verified result.
