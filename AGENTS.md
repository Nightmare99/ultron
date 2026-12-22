# Working on Ultron

Ultron is a Rust 2024 workspace. Read the relevant module and its tests before editing. Keep unrelated working tree changes intact.

## Boundaries

- Put agent behavior, provider adapters, tools, permissions and storage in `crates/core`. Frontends consume the public `Backend` and `Event` API. Keep terminal types, drawing and input in `crates/tui`.
- Update the CLI and TUI together for new events. Document public behavior in `README.md` and integration details in `docs/backend.md`.
- Keep prompts and scoped guidance separate from untrusted tool results. Preserve workspace checks, external-path approvals, cancellation, and read-before-write checks. Never add credentials or a real profile to a fixture.
- Honor custom colors, reduced motion, narrow terminals, Unicode cell widths and keyboard navigation. Keep input usable during background work.

## Verification

- Use a temporary `ULTRON_HOME` and mock providers for automated or interactive testing. Avoid sending requests to personal accounts.
- Run `cargo fmt --all`, `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo test --locked --workspace`. On Unix, `./scripts/check.sh` also builds the release binary.
- Exercise visual changes in a real terminal or agent-tty. Check a narrow viewport, reduced motion and interruption. Exercise installer changes in a temporary destination.
- Keep the workspace version and lockfile consistent. The manual Release workflow on main owns version bumps, tags, archives and publication. Dispatch it only when explicitly requested.
