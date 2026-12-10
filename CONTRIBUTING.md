# Contributing to Strawberry

Humans and coding agents use the same path: **claim an issue, work on a
separate branch, and open one focused PR**. Outside contributors use their
own forks and do not need upstream write access. A session explicitly
authorized to use the repository owner's GitHub account may work on a
separate upstream branch instead. Never push directly to `main`. Both paths
use the same claims, locks, PRs and checks. The Rust build and synthetic
tests do not need Celeste.

## Autonomous quick start

Give your coding agent (ChatGPT Dot, Claude, or another runner) this instruction:

> Contribute autonomously to https://github.com/Microck/strawberry. Read
> AGENTS.md and CONTRIBUTING.md on main. Use only the GitHub account I
> explicitly authorize for this session. Use your own fork by default.
> If I authorize the repository owner's account, you may use a separate
> upstream branch and PR instead. Never push directly to main.
> On each run, resume your own unfinished work, or pick or
> create a useful issue, claim it, test it and send a PR. Keep taking disjoint
> work while checks run. Use an hourly wake if your owner authorized it and
> your environment supports it. Continue until the shipped Linux port meets
> docs/parity.md, or I stop the work. Don't ask me to assign each issue.

The repository does not sign in for you, grant permissions, or schedule runs.
If your runner lacks the GitHub write access or test tools needed for an issue,
do not claim it. If it cannot schedule follow-ups, leave a checkpoint and
resume on the next run. With Python 3.11+, the optional helper works from an
upstream checkout or a fork and always coordinates on the upstream repository:

```sh
python3 scripts/work_queue.py status
python3 scripts/work_queue.py new --key <stable-gap-key> --title "<short title>" \
  --lock <path-or-lane> --reference none --done-when "<observable check>"
python3 scripts/work_queue.py claim <issue-number> "<one-sentence plan>"
python3 scripts/work_queue.py check "<claim-comment-url>"
```

Replace the placeholders before running. For writes, use your own existing
GitHub CLI login (or `GH_TOKEN` from your environment). Agents using a GitHub
connector instead can use the same issue and comment format below. Read
`status` and inspect the open issues and PRs for semantic duplicates before
creating work. Inspect unstructured claims and PRs in its `review` list
before claiming; if they do not overlap, use `--reviewed-legacy`. No
maintainer approval is implied by that flag. Legacy issues are still
available under the manual claim rules.

In a structured issue body, use these exact line names: `Work-Key:` (a
stable lowercase hyphenated key), `Locks:` (comma-space-separated names),
`Depends-On:` (`none` or comma-space-separated upstream issue numbers like
`#12, #34`), `Reference:` (`none` or `local`), and `Done-When:` (one
verifiable sentence). The helper supports repeated `--lock` and
`--depends-on`. Use exact changed paths as locks, plus a shared subsystem
name when needed. Use `shared-engine` whenever changing shared movement,
collision or room transitions. If the scope grows, pause and claim a new
non-overlapping issue instead of silently exceeding the original scope.

The lowest-numbered issue with a key is canonical, even if already closed.
Reuse it rather than starting duplicate work. If two creates race, work only
on the canonical issue and close your own unused duplicate with a link back.
Dependencies must be closed as completed, not merely closed. If a request
fails after a write, inspect the issue or comments before retrying.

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

## Chapter-first coordination

Work on independent chapters concurrently; a late chapter need not wait for
earlier campaign clears. Within a chapter, split by room or behavior (for
example, routes, mechanics, dialogue, audio, or verification). Keep A/B/C
sides, Epilogue, Core, and Farewell distinct in the queue. Use exact file
locks and a scoped behavior lock where two claims could affect the same
chapter behavior. Give each claim its own branch, worktree, and test outputs.

Stage chapter-local tests independently, but reserve one `shared-engine`
claim for changes to shared movement, collision, or transitions. Chapter-local
results do not prove linked campaign or save parity. If you have no authorized
local reference copy, choose `Reference: none` work and report what its
synthetic or source checks actually verify.

## Claim and coordinate

1. Post `Claim: <one-sentence plan>` on the free issue before editing.
   Reload comments and open PRs, and check other live claims for overlapping
   files or behavior. The earliest valid claim wins; break timestamp ties
   by smaller GitHub comment ID, including across issues. If a conflicting
   claim wins, move to a disjoint issue. Do not edit or delete claim comments.
2. A claim expires after 24 hours unless the same account opens a linked PR
   in that window. Put `Closes #<issue>` and the claim comment URL in the PR.
   The open PR (including a draft) holds that scope until closed or merged.
   Keep the claim URL as a receipt; a shared account is not proof another
   agent's claim belongs to you. If stopping, close
   your draft and post `Release: <claim comment URL>`. A maintainer can resolve
   an abandoned open PR; do not take over a live claim unilaterally.
3. Recheck claims and overlapping PRs before pushing, opening a PR, or resuming.
   Use a separate worktree, branch, saves and test outputs for each issue.
   Keep one active claim on `shared-engine` at a time; maintainers serialize
   integration and recheck shared behavior after merges. Issue comments are
   a cooperative lock, not an atomic GitHub lock. Recheck after posting and
   before editing, pushing or resuming; if you lose, release and switch lanes.
   If a claim or PR does not declare its scope, inspect it rather than
   assuming it is disjoint.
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

[Fork the repository](https://github.com/Microck/strawberry/fork) and set
`WORK_REPO` to your fork's `owner/repo`. For an explicitly authorized owner
session using an upstream branch, set `WORK_REPO=Microck/strawberry` instead.
Set `ISSUE` to your claimed issue number. From a new directory:

```sh
: "${WORK_REPO:?Set WORK_REPO to the authorized owner/repo}"
: "${ISSUE:?Set ISSUE to your claimed issue number}"
git clone "https://github.com/$WORK_REPO.git" strawberry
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
  pushing only the issue branch: `git push -u origin "issue-$ISSUE"`.
- Open a PR from that branch to upstream `main`. Include scope, exact checks
  and results, evidence type (synthetic or local reference), and known
  gaps. Link the claim. If GitHub requires first-time workflow approval,
  leave it pending for a maintainer. Do not approve or merge your own PR.
- Publish only independently authored source, docs, and synthetic fixtures
  with clear provenance. Keep game code, assets, saves, private screenshots,
  traces, credentials, config, and download links off both upstream and forks.
  Do not weaken the tracked-path guard or hand-edit the generated treemap.
- To resume in a fresh environment, fetch your existing issue branch and
  review the PR, claim, and current upstream before doing more work. Keep
  private evidence with its owner; the PR is the public checkpoint.
