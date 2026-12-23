# Update a skill without losing local edits

Work offline on one skill at a time. Supply three separate, trusted directories, each containing
`SKILL.md`. Use the exact unmodified upstream version you originally installed as `--base`,
your edited copy as `--active` and a reviewed new release as `--upstream`. The command does
not discover installations, fetch sources, run skill code or edit package manager records.

```sh
agent-skills status --active my-skill --base original
agent-skills update --active my-skill --base original --upstream next --backup rollback --check
agent-skills update --active my-skill --base original --upstream next --backup rollback
```

- `status` compares file contents and Unix permission bits. Exit 1 means local changes.
- `update --check` computes the merge without writing. Review `would_change` and any `conflict`.
  Unilateral changes, including file additions and deletions, carry over. Concurrent text edits
  use Git's `merge-file`. A failed merge, including an unavailable Git command, a competing
  deletion or incompatible permission changes, stops the update with exit 1 and the first affected path.
  Resolve differences in a separate copy before retrying. Review the merged instructions before use.
- `update` stages and checks the result before replacing the active directory. Use a fresh backup
  path outside all three trees on the same filesystem with an existing parent. An unchanged result
  creates no backup. Keep `next` as the base for the following upgrade.
- Exit 0 means success. Exit 2 indicates invalid arguments, unsupported files or an operational error.
  Add `--brief` for compact JSON.

## Undo an update or recover after interruption

```sh
agent-skills restore --active my-skill --backup rollback
```

This moves the current directory, including any later edits, to `rollback/displaced` and puts
`rollback/before` back in place. If interrupted between the two renames and the active directory
is missing, use the following command instead.

```sh
agent-skills recover --active my-skill --backup rollback
```

Both operations verify the original destination and SHA-256 snapshot record before moving files.
Each snapshot can be restored once. If staging failed before installation, the active directory
remains in place. Inspect any leftover staging files in the backup before removing them.

Use stable inputs and keep other editors and installers idle during replacement. The command takes
a nonblocking advisory lock on the active parent. Readers may briefly see a missing directory.
Use distinct paths without nesting. Only UTF-8 paths, regular files and directories are supported.
Each tree is limited to 4096 entries and 16 MiB. Symlinks are rejected inside skills and at their roots.
The new skill directory is private to the user. Empty directories, directory metadata, ACLs and
extended attributes are outside the merge. Keep backups private.
