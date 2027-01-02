# Project settings

## Read before implementing

- Workplace: use a task branch in the current checkout. For concurrent work,
  check `git worktree list` and use `git worktree add` for a separate worktree per task.

## DevPipeline

Use `pipeline` as the entry point for delivery. For a direct assignment,
work here. After discussion, follow the pipeline's handoff rules and
include the agreed issue revision. Resume corrections on the same task.
Use `plan` for planning and `implement-plan` for agreed stages.
For tracking see [issue-tracker.md](issue-tracker.md).

Show the checked PR and evidence to the owner. Agents stop before merge,
even on green CI. Do not run the optional merge helper. Only the owner
merges and publishes releases. See [releasing.md](releasing.md).

## Delivery checks

- Delivery route: open a focused PR to `verf1x/herdr-app` (base `master`) for squash merge.
  Agents may implement, test, review, open PRs, address feedback and fix CI failures.
- Delivery checks: run `just build` and `just check` before opening the PR.
- Required CI: `test` must pass on the PR head, including dependencies and
  platform tests on Linux, macOS and Windows.
- After a merge: update the clean `master` checkout with `git pull --ff-only`.
  Stop only processes and stands started for this task, including
  `scripts/sandbox down` for its Linux sandbox. Remove only the task's clean,
  inactive worktree with `git worktree remove <path>`. After confirming the
  merged head and checking for subsequent commits, remove the task branch
  locally and on its source remote if still present. Preserve unrelated work.
- Owner gate: owner. `verf1x` must approve the checked revision of each fork PR. Agents never merge.

## Read at the verify step

- Verification: verify user-visible changes and key task scenarios on the checked commit.
- Verifier: a fresh agent that did not implement the change uses `verify-app`
  and follows [testing.md](testing.md).
- Verification report: keep `.evidence/report.md` and supporting files in `.evidence/`.

## Read by `pr`

- Evidence: attach evidence to the GitHub PR. Treat attachments as public
  and permanent. Publish only material safe for public access.

## Read when choosing tests

- Testing strategy: `docs/agents/testing.md`.

## Read by every skill: rules kept from the project

- `CONTRIBUTING.md`: discuss larger changes in an issue first. Shipped mods
  and layouts accept fixes only.
- `AGENTS.md`: obtain the fork owner's approval before extending the core or breaking
  API compatibility. Only `verf1x` publishes fork releases.
