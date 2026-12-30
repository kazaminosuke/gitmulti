# gmulti (gm)

[日本語](README_JA.md)

`gm` runs the system's Git and adds what Git does not do:

- **Scans every push for secrets**, including older commits, commit messages and tags that the push would send.
- **Saves commits before they are replaced or deleted**, on the remote and in your clone.
- **Copies the primary repository to independent backup targets.** One broken service does not affect the others.
- **Restores** lost work into a new local branch or a new directory.
- **Speaks JSON** with stable error and exit codes, for scripts and AI agents.

It is written in Rust, has no GUI, and is made for one user on Linux. Windows was kept in mind but never built or tested.

## Status

Version 0.1. The core, the CLI and the `generic` and `rclone` providers were tested with real tools on local
repositories. **No provider was tested by writing to a real account.** Many providers are written from source code or
documentation only. [docs/PROVIDERS.md](docs/PROVIDERS.md) states for each one what works, what does not and how it
was checked.

## Install

```sh
cargo install --path crates/gm-cli --bin gmulti --locked   # command: gmulti
cargo install --path crates/gm-cli --bin gm --locked       # command: gm
```

GraphicsMagick also installs a `gm` command. If you use it, install only `gmulti`; both are the same program.
You also need Git 2.31 or later (tested only with 2.98.0) and [gitleaks](https://github.com/gitleaks/gitleaks) 8.19 or later. See
[docs/INSTALL.md](docs/INSTALL.md).

## First steps

```sh
gm doctor                                    # what is installed, what is missing
gm push -u origin main                       # scan, push, verify
gm backup add mirror git@example.org:me/project.git
gm backup add cloud rclone-bundle://my-crypt-remote/project
gm sync --status                             # compares the real remote refs
```

After that, `gm push` also updates the backup targets.

```sh
gm push --force-with-lease                   # prints the plan and a plan ID, changes nothing
gm push --force-with-lease --confirm <ID>    # saves the old commits, then replaces them
gm history                                   # what gm did
gm restore --op <OPERATION>                  # the old commits, in a new local branch
```

## Documents

| Document | Contents |
| --- | --- |
| [docs/CLI.md](docs/CLI.md) | Every command and option (generated) |
| [docs/PROVIDERS.md](docs/PROVIDERS.md) | Providers, capabilities, limits (generated) |
| [docs/INSTALL.md](docs/INSTALL.md) | Install, update, uninstall (Japanese) |
| [docs/AUTH.md](docs/AUTH.md) | Logins, identities and their backup (Japanese) |
| [docs/RECOVERY.md](docs/RECOVERY.md) | What to do when something is lost or leaked (Japanese) |
| [docs/SECURITY.md](docs/SECURITY.md) | Security design and its limits (Japanese) |
| [docs/AGENT_TEMPLATE.md](docs/AGENT_TEMPLATE.md) | Text for the instruction files of AI agents |
| [docs/PLAN.md](docs/PLAN.md) | Design decisions (Japanese) |
| [AGENTS.md](AGENTS.md) | For people and agents who change this code |

## License

MIT or Apache-2.0, at your option.
