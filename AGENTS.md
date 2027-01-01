# Herdr app

The Herdr 2 desktop app (`herdr-app`): a native GPUI client of
[herdr-core](https://github.com/herdrdev/herdr-core). Can (`ogulcancelik`)
maintains the upstream project. The owner and maintainer of this fork is `verf1x`.

If AGENTS.local.md exists, read it too: the maintainer's local rules.

## Language

Write to people in Russian: replies, issues, specs, PRs and reports.
Write agent instructions and skills in English.

## Agent skills

Use DevPipeline in this repository. Read `.agents/skills/pipeline/SKILL.md`
and `docs/agents/project-settings.md` for implementation, fixes, resuming
work, verification, PRs and release requests. Stop at the owner's gate.
Keep discussions and planning in chat. When asked to record a task or
spec, use `define-task` and update the existing GitHub issue when possible.
Keep `wayfinder` for existing maps.

### Issue tracker

Track issues and specs in GitHub Issues for verf1x/herdr-app.
See `docs/agents/issue-tracker.md`.

### Triage labels

Use the five standard labels in `docs/agents/triage-labels.md`.

### Domain docs

Use one root glossary and one set of ADRs. See `docs/agents/domain.md`.

### Delivery

Open a PR to `verf1x/herdr-app` (base `master`). `verf1x` approves. Agents never merge.
See `docs/agents/project-settings.md`.

### Workplace

Work on a task branch. Use a separate worktree for concurrent tasks.

### Testing

Follow `docs/agents/testing.md`. For a missing kind of change,
ask the owner once and add the agreed row.

## Project rules

### Compatibility

Preserve compatibility with released versions and installed user data.
Discuss breaking changes and removal of compatibility code with the maintainer
before changing documented behavior.

The mod API (`gpui-kit.d.ts` and `defaults/herdr.d.ts`) is locked in `api/` and
`api/released/`. After adding to it, run `just api-update` so the new
declarations show up in the PR diff; a breaking change fails the TypeScript
compatibility check and needs the fork owner's OK (`just api-bless`) before landing. Before
tagging a release, run `just api-bless` so shipped additions advance the
`api/released/` compatibility floor (`just pre-release` fails if `api/released/`
is behind `api/`).

### Before you grow the app's core: ask the fork owner

The app's core (the model, machine layout documents, commands, and shared mod APIs)
stays small; everything else is mods. Before adding anything to it, answer
these three, then discuss with the fork owner and wait for approval:

1. Does the app itself act on it (it changes what the app does, not only
   how something looks)?
2. Can only the app see it (e.g. a change that happens while no mod is
   watching)?
3. Can mods not do it correctly, even with care?

If all three are no, it belongs in mods (their shared storage, their own
code), even at the price of some repetition. Discuss requests to upstream herdr-core with Can.

`herdr-app --skill` prints the window manual in `src/SKILL.md`.
Keep it current when changing agent-facing behavior.

### The guide users' agents read

`defaults/AGENTS.md` is written into every user's `~/.config/herdr-app` on
every start: it's how their agents learn what the app can do. A change to
what users or agents can do (a command, a setting, a layout or mod
feature, a file) updates it in the same commit. `cargo test` checks that it
names every command and settings.json key; the rest is on you. Keep it a
map with rules and short examples: the `.d.ts` files are generated and are
the full API.

### What ships in the box

`defaults/` is built into the app: mods, `layouts/*.json`, `keys.json`
(Linux, Windows) and `keys.macos.json` (Mac). Shipped layouts and mods are
replaced on start; edited versions are moved to personal copies. Layout
clicks are kept separately. `keys.json` is installed when missing; files matching
an earlier shipped original byte-for-byte are upgraded to the current defaults.
Edited keys files are never replaced. Keep release originals in
`src/keys/shipped/` when changing defaults.

### Platform differences

Gate per OS only where the OS really behaves differently. A one-line
`cfg!(windows)` next to the quirk is fine, with a comment saying why; anything
bigger goes behind one small module per concern rather than `#[cfg]` spread
through shared code. Give the quirk a test on its platform and keep the other
platforms' behavior unchanged (and tested). Windows and macOS changes are
checked on those systems, not only by cross-compiling.

### Building and testing

See `docs/agents/testing.md` for build commands and sandbox usage.
On Linux, test UI changes in the sandbox. Never fake input on a real display.

Never run a bare `target/*/herdr-app` (no arguments) on a machine where you
also use the app without `HERDR_APP_HOME` pointing at a scratch home: it
opens a second window on your real setup. Subcommands and `--help` only
talk.

Never stop, signal, or restart someone else's app or core. Use an isolated
app home and core session for testing.

### Contributing

Use single-line lowercase conventional commits without AI co-author lines.
Only `verf1x` publishes fork releases. See `docs/agents/releasing.md` for release and CHANGELOG rules.
