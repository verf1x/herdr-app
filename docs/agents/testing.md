# Testing strategy

Use these tests for the corresponding changes. Ask the owner once for a
missing kind of change and add the agreed row.

| Kind of change | Where it is checked | Kind of test |
| --- | --- | --- |
| App logic | Rust modules in `src/` and `crates/` | Unit tests |
| Commands and mod API | `tests/commands.rs`, `tests/api_lock.rs` | Integration and compatibility tests |
| Mods and scripts | `scripts/*.test.ts` | Bun tests via `bun run test:scripts` |
| UI | Linux sandbox and `tests/shot_pixels.rs` | Interaction scenarios and screenshot checks |
| Platform behavior | Affected OS and supported CI platforms | Native regression tests |

Use synthetic data, local fixtures and isolated app homes and core sessions.
Never use a user's running app, core or personal data.

## Building and testing

`just build`, `just test` (what CI runs, on Linux), `just check` (the tests).
`just install` builds and installs the desktop app using the platform installer.
On Windows it updates `%LOCALAPPDATA%\Programs\herdr-app` and the Start menu;
quit and reopen Herdr to use the new build. Windows recipes use PowerShell by default;
`just --shell pwsh --shell-arg -Command <recipe>` uses pwsh.

On Linux, test UI changes in the sandbox: `scripts/sandbox up`, then `do
<command> [json]`, `status`, `shot` (screenshot), `move|click|drag`
(pointer input, window px), `type`, `key <keysym> [Control_L ...]`, `hc
...`, `restart`, `down`. It has its own core, home and a headless display
(Weston + Xwayland) under `/var/tmp/herdr-app-sandbox`, so nothing pops up
on your screen. Never fake input on a real display. Run `scripts/sandbox
down` when done.
