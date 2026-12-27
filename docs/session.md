# agent-session

Keep all release binaries together and use the same release path throughout a
task. Start in an empty, owner-only directory on a trusted local filesystem.

After an [installer upgrade](../INSTALL.md#updating-an-existing-installation),
the new launcher can resume an existing task by comparing both pins against
a single retained older release in the same user-owned releases directory.
It runs the task’s original pinned binaries. If verification fails, use the
original verified version path and check the pins before continuing.

```sh
task=$(mktemp -d)
agent-session "$task" init
agent-session "$task" batch <<'ITEMS'
add A "Build package" "Package opens" 1
start A builder
ITEMS
agent-session "$task" show
```

Record the token printed after `attempt A`. After actually testing the package,
use `agent-session "$task" verify A "$token" build.log`. Keep reports relative to
the task root. Once the tester has recorded a separate verdict for the whole
candidate, mark completion only after both commands succeed.

```sh
agent-session "$task" finish PASS review.log &&
  agent-session "$task" check
```

Use `agent-session "$task" --help` or `agent-session "$task" add --help` without
changing the task. For two existing prerequisites, use
`agent-session "$task" add Ship Release Approved 1 QA REV`.
An incomplete check returns 3 and prints a `next` line below the progress.
At 99%, it tells you whether work remains or a separate acceptance report is
needed. If the stored report matches item evidence, it names the item.
See [plan commands](plan.md) for evidence paths, dependencies and reassignment.
Batch takes one command per line with shell quoting, literal
hashes and no expansion. A failed validation rejects the whole batch. Line numbers include blank lines.

The launcher compares both pinned helpers in native/ against the release
and serializes commands with [agent-lock](lock.md) in plan-lock/. Keep all
three directories, including tasks/. Use the original writer for older tasks.
Never edit tasks/execution.plan or its generated view tasks/execution.md.
Each file is replaced atomically, state first. If interrupted, inspect the lock
and the actual task state before retrying. Use show to rebuild a missing or
stale generated view. Save manual edits separately before moving an edited
view aside. Checksums detect accidental edits and cannot authenticate untrusted data.
