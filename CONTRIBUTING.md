# Contributing to Strawberry

Humans and coding agents use the same path: **claim an issue, work in your
fork, and open one focused PR**. The Rust build and synthetic tests do not
need Celeste. Use a GitHub account you already control and have authorized
for this work; no write access to the upstream repository is needed.

## Find and claim a small task

1. Check [ready issues](https://github.com/Microck/strawberry/issues?q=is%3Aissue+is%3Aopen+%22%5BReady%5D%22+in%3Atitle)
   and [open pull requests](https://github.com/Microck/strawberry/pulls), including
   drafts. An issue whose title starts with `[Ready]` defines one outcome and
   its allowed files or subsystem. Work only on that scope. If it overlaps an
   existing claim, pick another task. If none are available, propose a scoped
   issue instead of starting untracked work on shared code.
2. If the issue is free, post a new `Claim: <one-sentence plan>` comment
   using your own GitHub account. Reload the issue comments (not search) and
   confirm your comment is the earliest valid claim before editing. To
   break a tie, use GitHub's ascending comment ID order. A claim is valid
   only if it was posted while the issue was free. Never claim in advance
   or edit/delete a claim; each contributor takes one issue at a time.
3. A claim lasts 24 hours from the server timestamp unless the same account
   opens a linked PR (draft is fine) during that window. Link the claim
   comment in the PR and put `Closes #<issue>` in its description. An open
   linked PR from the claimant holds the slot until it is closed or merged.
   If you stop, close any draft and post `Release: <claim comment URL>`.
   If an open PR looks abandoned, let a maintainer resolve it before taking
   over. Other contributors cannot release someone else's claim.
4. Recheck the issue, claim, and overlapping work before pushing, opening a
   PR, or resuming after a pause. If two people started, the earliest valid
   claim keeps the task. This is a coordination rule, not a GitHub permission
   lock; maintainers resolve ambiguous claims and merge in order.

Keep separate worktrees, branches, local saves, and test outputs. Shared
movement, collision, room-loop code, and integration are maintainer lanes
unless a `[Ready]` issue explicitly carves out a slice. If your task grows
into another scope, pause that part and coordinate in the issue.

## Set up and check locally

Use Git, Rustup and Python 3.11+. The checkout pins Rust 1.85.1 with `rustfmt`
and `clippy`. On Linux, only the opt-in preview needs the system SDL2
runtime; see [debug viewport](docs/debug-viewport.md) for details.

[Fork the repository](https://github.com/Microck/strawberry/fork), then
set `FORK` to your own fork's `owner/repo` and `ISSUE` to your claimed
issue number. From a new directory:

```sh
: "${FORK:?Set FORK to your fork's owner/repo}"
: "${ISSUE:?Set ISSUE to your claimed issue number}"
git clone "https://github.com/$FORK.git" strawberry
cd strawberry
git remote add upstream https://github.com/Microck/strawberry.git
git fetch upstream main
git worktree add -b "issue-$ISSUE" "../strawberry-issue-$ISSUE" upstream/main
cd "../strawberry-issue-$ISSUE"
rustup toolchain install 1.85.1 --profile minimal --component rustfmt --component clippy
```

Run these from that worktree before editing to get a baseline, and again
before pushing. Stage any new files before the tracked-path check.

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets --all-features -- -D warnings
cargo test --locked --offline
python3 -m unittest discover -s scripts
python3 scripts/check_tracked.py
```

For SDL changes, also run `cargo test --locked --offline --features sdl2`
on Linux with SDL2, and exercise the affected preview. For original-game
parity, use your own local Linux 1.4.0.0 copy and the
[evidence plan](docs/parity.md). If you cannot run that reference, use a
synthetic task or report the gap. Passing synthetic checks is not parity.

## Send and hand off

- Fetch current upstream `main`, resolve conflicts in your own branch, and
  re-run affected checks. Stage named paths and audit `git diff --cached`
  before committing. Then inspect `git diff upstream/main...HEAD` before
  pushing to your fork: `git push -u origin "issue-$ISSUE"`.
- Open a PR from your fork to upstream `main`. Include scope, exact checks
  and results, evidence type (synthetic or local reference), and known
  gaps. Link the claim. If GitHub requires first-time workflow approval,
  leave it pending for a maintainer. Do not approve or merge your own PR.
- Publish only independently authored source, docs, and synthetic fixtures
  with clear provenance. Keep game code, assets, saves, private screenshots,
  traces, credentials, config, and download links off both upstream and forks.
  Do not weaken the tracked-path guard or hand-edit the generated treemap.
- To resume in a fresh environment, fetch your existing fork branch and
  review the PR, claim, and current upstream before doing more work. Keep
  private evidence with its owner; the PR is the public checkpoint.
