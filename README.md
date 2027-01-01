# GitMulti

[日本語](README_JA.md)

`gmulti` runs the system's Git and adds what Git does not do:

- **Scans every push for secrets**, including older commits, commit messages and tags that the push would send.
- **Saves commits before they are replaced or deleted**, on the remote and in your clone.
- **Copies the primary repository to independent backup targets.** One broken service does not affect the others.
- **Restores** lost work into a new local branch or a new directory.
- **Speaks JSON** with stable error and exit codes, for scripts and AI agents.

It is written in Rust and made for one user on Linux. Windows was kept in mind but never built or tested.

`gmulti-gui` is a window for the same work that people do by hand: logins, keys, official programs, cloud storage, backup
targets, restore, findings and checks. It uses the same code and settings, is installed separately, and the command line never needs it.

## Status

Version 0.1. Every feature that the 17 providers allow is implemented. In December 2026 pushes, copies and
restores were tested with real accounts at eleven of them. What is left was tested with the real programs on an
isolated computer, or only against substitutes.
[docs/PROVIDERS.md](docs/PROVIDERS.md) lists for each feature whether it exists and, separately, how it was tested.

`gmulti provider setup <ID>` shows what a provider still needs. `gmulti provider verify <ID>` tests it with the real
service, in one repository that exists only for this test.

## Install

```sh
cargo install --path crates/gm-cli --bin gmulti --locked
```

`--bin gm` installs the same program under a short name. Do that only if `gm` is free: GraphicsMagick has a command
and some shell configurations have an alias with that name. `gmulti doctor` reports both.
The window is a program of its own, and its build is much larger:

```sh
cargo install --path crates/gm-gui --locked   # docs/INSTALL.md shows how to add it to the launcher
```

You also need Git 2.36 or later (tested only with 2.98.0) and [gitleaks](https://github.com/gitleaks/gitleaks) 8.19 or later. See
[docs/INSTALL.md](docs/INSTALL.md).

## First steps

```sh
gmulti doctor                                    # what is installed, what is missing
gmulti push -u origin main                       # scan, push, verify
gmulti backup add mirror git@example.org:me/project.git
gmulti storage add usb local                     # storage of rclone; `storage encrypt` puts a crypt remote on top
gmulti backup add cloud rclone-bundle://my-crypt-remote/project
gmulti sync --status                             # compares the real remote refs
gmulti sync --verify                             # reads every backup back from outside this computer
```

After that, `gmulti push` also updates every enabled backup target, whatever kind of service it is. Nothing is sent when
nothing changed. A target that fails does not make the push fail: GitMulti reports it separately (exit code 11) and the
next push or `gmulti sync` tries again. Networks that publish permanent data are off until you enable them.

```sh
gmulti push --force-with-lease                   # prints the plan and a plan ID, changes nothing
gmulti push --force-with-lease --confirm <ID>    # saves the old commits, then replaces them
gmulti history                                   # what gmulti did
gmulti restore --op <OPERATION>                  # the old commits, in a new local branch
gmulti primary rebuild --from <BACKUP>           # copies a backup to a new, empty primary repository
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
| [docs/BACKUP_COMPARISON.md](docs/BACKUP_COMPARISON.md) | Ways to back up through rclone, compared (Japanese) |
| [docs/PLAN.md](docs/PLAN.md) | Design decisions (Japanese) |
| [AGENTS.md](AGENTS.md) | For people and agents who change this code |

## License

Copyright (c) 2026 kazaminosuke. Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option (`MIT OR Apache-2.0`). Unless you state otherwise, a contribution that you submit is licensed the same way.

The code was written with an AI model (see the commit messages). It was compared with the projects whose source code was
read for it, and no copied code was found. The libraries that Cargo downloads have their own licenses:
[THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md) has their texts, and for the window
[its own list](crates/gm-gui/THIRD-PARTY-LICENSES.md) and [NOTICE.md](crates/gm-gui/NOTICE.md), which covers the font. Whoever
distributes a finished program has to include them. CI checks the lists and refuses libraries with other licenses.
