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
use `agent-session "$task" verify A "$token" build.log`. Relative report paths
start at the task root.

## Final acceptance

For new sessions from 0.5.0, verify every live item and then assign an independent
tester to assess the entire task at the intended stage. Identify the exact
candidate with a revision or manifest digest. Keep the original pinned commands
and acceptance process for older sessions.

```sh
agent-session "$task" start-final qa "$revision" local
```

Send the tester the original token from `attempt FINAL TOKEN`, the candidate,
the stage and the task criteria. Ask for a separate JSON file recording the
actual observations and the original evidence locations. This example uses
placeholders for the token and revision.

```json
{
  "verdict": "PASS",
  "scope": "whole-task",
  "tester": "qa",
  "attempt": "<32 lowercase hex characters>",
  "candidate": "<revision>",
  "stage": "local",
  "evidence": "Opened the package and checked the version against the manifest. See qa/package.log."
}
```

The root agent must compare the file with the actual independent tester's response
and confirm coverage before finishing. A token and checksum cannot authenticate
the writer or judge whether the tests suffice. Use exactly these seven string
fields, with no duplicates, and nonblank evidence. Use a regular UTF-8 file up
to 1 MiB, separate from item reports, without URI schemes, links or `..`.
Mark completion only after both commands succeed.

```sh
agent-session "$task" finish PASS review.json &&
  agent-session "$task" check
```

Each `start-final` issues a fresh token. Changes to scope, dependencies or item
state invalidate the assignment and verdict. Reassign when the candidate or
stage changes. Priority edits preserve acceptance. `show` and `check` recheck
the file against its original SHA-256. Missing or changed evidence drops
progress below 100% and makes `check` return 3. Restore the exact original
file or assign a new review.

## Commands and recovery

Use `agent-session "$task" --help` or `agent-session "$task" add --help` without
changing the task. For two existing prerequisites, use
`agent-session "$task" add Ship Release Approved 1 QA REV`.
An incomplete check returns 3 and prints a `next` line below the progress.
Once all items are verified, it suggests `start-final` or `finish PASS FILE`
according to the assignment. If the stored report matches item evidence, it names the item.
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
