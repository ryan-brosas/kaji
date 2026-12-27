### Worktree cleanup

Inventory with git worktree list --porcelain. For each candidate check ownership, locks, HEAD, uncommitted and untracked files, unpushed work and independent evidence of integration. Skip the active checkout, uncertain work, locks and dirty trees. Show candidates first. Remove only authorized worktrees with git worktree remove and no force. Recheck the list. Leave branches, caches, simulators and unrelated paths alone.
