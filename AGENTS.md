# Strawberry agent guide

Start with [the autonomous queue quick start](CONTRIBUTING.md#autonomous-quick-start).
ChatGPT Dots, Claude and other coding agents use the same queue as humans.

1. Check upstream `main`, issues, claims and PRs, including drafts. Choose
   [disjoint chapter work](CONTRIBUTING.md#chapter-first-coordination) that
   moves the [full port](docs/parity.md) forward. Run
   `python3 scripts/work_queue.py status` or read the queue via GitHub.
2. If there is no suitable open issue, create a scoped `[Ready]` issue with
   a stable work key, prerequisites, file/subsystem locks and a testable finish.
   Post a claim and recheck its exact comment URL before editing. Do not wait
   for a maintainer to assign an issue, including one you created yourself.
3. Use a separate branch, worktree and test data per claim. Audit changes
   and open one focused PR per issue. Outside contributors push to their
   own forks. A session explicitly authorized to use the repository owner's
   GitHub account may push a separate branch to upstream instead, never
   directly to `main`. Same claims and checks apply. Maintainers handle merges.
4. While a PR waits, resume or start another disjoint issue. On a new run,
   resume your own claims before creating duplicates. Recheck before pushing.
   Repeat until the shipped Linux port passes acceptance or your owner stops.

Use your own authorized GitHub account. The repo cannot enable scheduling or
grant account permissions. Do not claim work you lack the access or tools to
advance. No game copy is needed for synthetic QA or docs.
Use only your own legally obtained reference copy when a task needs it.
Never upload original assets, private traces, recordings, or credentials.
