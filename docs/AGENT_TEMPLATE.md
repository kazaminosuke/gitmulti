# Text for the instruction files of AI agents

GitMulti never writes these files. Copy the block below yourself and add it to the end of the file; do not replace the file.
Paths can differ between versions of a tool, so check its documentation.

| Tool | User-level file |
| --- | --- |
| Claude Code | `~/.claude/CLAUDE.md` |
| Codex | `~/.codex/AGENTS.md` |
| Antigravity CLI | `~/.gemini/GEMINI.md` (not checked with a real installation) |

```markdown
## Git: use gmulti

- Use `gmulti` in place of `git` for push, pull, fetch and clone. It scans for secrets and updates the backups.
  Use `git` for everything else, such as rebase, merge and diff.
- Add `--json` and read `ok`, `error.code`, `error.hint` and the exit code. `gmulti <command> --help` explains the rest.
- Commit and push finished work without asking for a review of the diff first.
- Exit code 4 means that a push would replace or delete remote commits. Show me `error.details.plan`, and run it
  again with `--confirm <plan id>` only after I agree to that plan.
- Exit code 5 means that a secret was found. Remove it from the commits. Never use `git push` to get around it, and
  use `gmulti scan allow` only after I confirm that the finding is false.
- Exit code 6 means that something could not be scanned, so nothing was sent. For `uninspectable`, show me the files
  in `error.details`; only I decide whether an encrypted or damaged file may be sent.
- `"status": "waiting"` or `"replication": {"state": "unknown"}` is not a confirmed backup. Report it as it is, and do
  not call it finished. `gmulti sync --verify` reads the copies back.
- Exit code 11 after a push means that the push worked and a backup failed. Run `gmulti sync --retry-failed`, and tell
  me if it fails again.
- If a provider does not work, `gmulti provider setup <id> --json` names what is missing and how to get it. Logins and
  new identities are mine to make.
- A backup with the status `deferred` was left for later on purpose. Do nothing about it, and do not run
  `gmulti sync` in a loop.
- Exit code 8 is a network problem or a rate limit. Wait as long as `error.hint` says before you try again.
- Never run `gmulti provider verify` or enable a provider unless I ask for it.
- Never use `--allow-public`, `--purge-sensitive`, `gmulti history release`, `gmulti primary rebuild`,
  `gmulti archive request` or a secret export unless I ask for it.
- Lost commits: `gmulti history`, then `gmulti restore --op <operation>`.
```
