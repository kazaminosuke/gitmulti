# Working on GitMulti

## Layout

- `crates/gm-core`: Git, scanning, protected pushes, synchronisation, backups, configuration, the `Provider` trait.
  It must not depend on the CLI, print to the terminal or ask questions.
- `crates/gm-providers`: one descriptor and implementation for each service.
- `crates/gm-cli`: arguments, confirmation, text and JSON output. The program is `gmulti`; `gm` is an optional short name.
  Source text may say `` `gm push` ``: `output::named` prints the name that the user typed.
- `crates/gm-gui`: the window `gmulti-gui`, made with AntiWebUI. It uses only `gm-core` and `gm-providers`, and is a
  workspace of its own, so run Cargo inside its directory. What both programs need belongs in `gm-core`.

Design decisions and their reasons: `docs/PLAN.md`. Security limits: `docs/SECURITY.md`.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
GM_UPDATE_DOCS=1 cargo test -p gm-cli --test docs   # after changing the CLI or a descriptor
GM_TEST_REAL_TOOLS=/path/to/bin cargo test -p gm-cli # uses the real gitleaks in that directory
cd crates/gm-gui && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

After a change of `Cargo.lock`, write the license texts again (needs `cargo install cargo-about --version 0.9.3 --locked`):

```sh
cargo about generate -m crates/gm-cli/Cargo.toml --locked --fail about.hbs -o THIRD-PARTY-LICENSES.md
cargo about generate -m crates/gm-gui/Cargo.toml -c crates/gm-gui/about.toml --locked --fail about.hbs \
  -o crates/gm-gui/THIRD-PARTY-LICENSES.md
```

`.github/workflows/ci.yml` runs the same checks, compares that file and makes a release build.

## Rules

- Tests use `Sandbox` from `crates/gm-cli/tests/common`. It has its own HOME, PATH and configuration and no D-Bus
  session. Never let a test reach real repositories, credentials or services. `World` in `common/world.rs` adds
  substitutes for the services; every provider has a test in `providers.rs` that runs `gmulti provider verify` on them.
- A push that ended on this computer is no backup. `Provider::replication` says only what the official tool or the
  network says; when nothing can tell, it is `CopyState::Unknown`.
- Tests find no official tool of the real system (`common::system`). Experiments by hand need their own `XDG_*`
  directories too, not only `HOME`.
- Do not guess an API or a command. Use upstream source code or the real tool. If only documentation was available,
  set `Evidence::DocsOnly`.
- A `Feature` says two things that do not depend on each other: whether gm does it, and how that was tested.
  `Feature::SERVICE`, `TOOL` and `MOCK` are implemented; use the strongest one that was really seen. Never call a
  feature partial because nobody tested it, and never raise the test state because the code looks right.
- `Feature::impossible` is only for what the service has no legitimate way to do, with the exact reason. Look for
  another official way first. Unfinished work is `Missing` or `Partial`, and a test fails while any is left.
- Run programs through `exec::Cmd`, never through a shell. Put `--` or a checked value before user input.
- Secrets have the type `Secret`. They never go into arguments, logs, errors or files.
- Anything that replaces or deletes remote commits goes through `push::run` or `transfer::apply`.
- An official tool may send commits while it creates a repository. Keep them away from it, or call
  `scan::before_publication` first.
- `error.code`, exit codes and JSON field names are a public contract. Add, do not rename.
- `--json` and `--non-interactive` never skip a confirmation.
- Scan and send the same objects. Git settings that change either one are switched off in `git.rs` or refused.
- The window never shows a secret, and exports one only after an explicit yes. Its tests press the real buttons in a
  process of their own (`gm-gui/tests/common`). A new remark of a provider, or a new error or step in `gm-core` or
  `gm-providers`, needs Japanese in `gm-gui/src/ja.rs`.
- Look at a change of the window: `GM_GUI_PICTURES=<dir> cargo test --test pictures` in `crates/gm-gui` draws the pages
  and dialogs, and `GM_GUI_ONLY=<part of a name>` only some of them. Dialogs are made with `kit::modal` and `kit::sheet`.
- `gm-cli/tests/common/rad.sh` and `rclone.py` stand for the official tools in the tests of both programs.
- Every correction of a protection needs a test that fails without it.
