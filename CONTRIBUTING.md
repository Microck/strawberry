# Contributing to Strawberry

Humans and coding agents use the same path: **claim an issue, work in your
fork, and open one focused PR**. The Rust build and synthetic tests do not
need Celeste. Use a GitHub account you already control and have authorized
for this work; no write access to the upstream repository is needed.

## Run the queue until the port is done

Every contributor, including maintainers, can create a scoped `[Ready]`
issue, claim it, implement or verify it, and submit a PR without waiting
for a maintainer to assign it. Check [open issues](https://github.com/Microck/strawberry/issues)
and [open PRs](https://github.com/Microck/strawberry/pulls), including drafts,
before choosing work. Start with an unclaimed, unblocked issue. If there
is no suitable one, use the [parity plan](docs/parity.md) and current source
to choose the next missing behavior or verification. In the new issue give:

- **Scope:** the intended files and behavior or subsystem. Name the
  `shared-engine` scope too if changing shared movement, collision or room
  transitions, even if the implementation lives in separate files.
- **Prerequisites:** links to blocking issues, and whether a locally owned
  game copy is required. Do not mark an unmet dependency `[Ready]`.
- **Done when:** one observable result and the exact way to check it.

One issue per gap. If an issue already exists, use or narrow that issue
instead of filing a duplicate. If a distinct blocker appears, link a new
prerequisite issue and work on another unblocked scope in the meantime.

## Claim and coordinate

1. Post `Claim: <one-sentence plan>` on the free issue before editing.
   Reload comments and open PRs, and check other live claims for overlapping
   files or behavior. The earliest valid claim wins; break timestamp ties
   by smaller GitHub comment ID, including across issues. If a conflicting
   claim wins, move to a disjoint issue. Do not edit or delete claim comments.
2. A claim expires after 24 hours unless the same account opens a linked PR
   in that window. Put `Closes #<issue>` and the claim comment URL in the PR.
   The open PR holds that scope until closed or merged. If stopping, close
   your draft and post `Release: <claim comment URL>`. A maintainer can resolve
   an abandoned open PR; do not take over a live claim unilaterally.
3. Recheck claims and overlapping PRs before pushing, opening a PR, or resuming.
   Use a separate worktree, branch, saves and test outputs for each issue.
   Keep one active claim on `shared-engine` at a time; maintainers serialize
   integration and recheck shared behavior after merges. Claims coordinate work;
   GitHub does not enforce them as a lock.
4. If a PR is waiting for checks or review, pick or create another disjoint task.
   Claim only work you can advance. On a later run, resume open work first
   and check whether it has already shipped. Continue until the shipped Rust
   Linux build meets [full-port acceptance](docs/parity.md), or your owner
   cancels. If blocked everywhere, record the missing dependency instead of
   creating filler issues. An empty queue or green synthetic tests do not
   establish completion.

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
