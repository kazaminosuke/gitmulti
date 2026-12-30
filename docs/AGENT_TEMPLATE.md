# Text for the instruction files of AI agents

gm never writes these files. Copy the block below yourself and add it to the end of the file; do not replace the file.
Paths can differ between versions of a tool, so check its documentation.

| Tool | User-level file |
| --- | --- |
| Claude Code | `~/.claude/CLAUDE.md` |
| Codex | `~/.codex/AGENTS.md` |
| Antigravity CLI | `~/.gemini/GEMINI.md` (not checked with a real installation) |

If GraphicsMagick is installed, replace `gm` with `gmulti`.

```markdown
## Git: use gm

- Use `gm` in place of `git` for push, pull, fetch and clone. It scans for secrets and updates the backups.
  Other Git commands work the same with either.
- Add `--json` and read `ok`, `error.code`, `error.hint` and the exit code. `gm <command> --help` explains the rest.
- Commit and push finished work without asking for a review of the diff first.
- Exit code 4 means that a push would replace or delete remote commits. Show me `error.details.plan`, and run it
  again with `--confirm <plan id>` only after I agree to that plan.
- Exit code 5 means that a secret was found. Remove it from the commits. Never use `git push` to get around it, and
  use `gm scan allow` only after I confirm that the finding is false.
- Exit code 11 means that the push worked and a backup failed. Run `gm sync --retry-failed`, and tell me if it
  fails again.
- Never use `--allow-public`, `--purge-sensitive`, `gm archive request` or a secret export unless I ask for it.
- Lost commits: `gm history`, then `gm restore --op <operation>`.
```
