# Working on gmulti

## Layout

- `crates/gm-core`: Git, scanning, protected pushes, synchronisation, backups, configuration, the `Provider` trait.
  It must not depend on the CLI, print to the terminal or ask questions.
- `crates/gm-providers`: one descriptor and implementation for each service.
- `crates/gm-cli`: arguments, confirmation, text and JSON output. The program is `gmulti`; `gm` is an optional short name.
  Source text may say `` `gm push` ``: `output::named` prints the name that the user typed.
- A future `gm-gui` would use only `gm-core` and `gm-providers`.

Design decisions and their reasons: `docs/PLAN.md`. Security limits: `docs/SECURITY.md`.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
GM_UPDATE_DOCS=1 cargo test -p gm-cli --test docs   # after changing the CLI or a descriptor
GM_TEST_REAL_TOOLS=/path/to/bin cargo test -p gm-cli # uses the real gitleaks in that directory
```

`.github/workflows/ci.yml` runs the same checks and a release build.

## Rules

- Tests use `Sandbox` from `crates/gm-cli/tests/common`. It has its own HOME, PATH and configuration and no D-Bus
  session. Never let a test reach real repositories, credentials or services.
- Do not guess an API or a command. Use upstream source code or the real tool. If only documentation was available,
  set `Evidence::DocsOnly` and mark the capabilities `Partial`.
- `Support::Yes` means that it was seen to work. Everything else is `Partial` or `No` with the exact reason.
- Run programs through `exec::Cmd`, never through a shell. Put `--` or a checked value before user input.
- Secrets have the type `Secret`. They never go into arguments, logs, errors or files.
- Anything that replaces or deletes remote commits goes through `push::run` or `transfer::apply`.
- `error.code`, exit codes and JSON field names are a public contract. Add, do not rename.
- `--json` and `--non-interactive` never skip a confirmation.
- Scan and send the same objects. Git settings that change either one are switched off in `git.rs` or refused.
- Every correction of a protection needs a test that fails without it.
