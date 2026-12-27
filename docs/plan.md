# agent-plan

Keep a checklist across sessions. Use a new file in an existing, trusted local
directory. Start with `show` when resuming work. Each write returns the current
progress, so a separate read is optional.

```sh
agent-plan work.plan batch --brief <<'JSON'
[
  ["add", "A", "Build package", "Package opens", "2"],
  ["add", "B", "Run example", "Example prints 42", "1", "A"],
  ["start", "A", "builder"]
]
JSON

# Record the token with the assignment. Run the actual checks separately.
agent-plan work.plan show
agent-plan work.plan verify A "$token_a" build-report.json --brief
agent-plan work.plan start B tester --brief
agent-plan work.plan verify B "$token_b" example-report.json --brief
agent-plan work.plan finish PASS acceptance.json &&
  agent-plan work.plan check --brief
```

Set `token_a` and `token_b` from `attempts.A` and `attempts.B` in the corresponding
short assignment results. Full results put these fields under `data`. Save the
original tokens so a late reply cannot be credited to a replacement worker.
Use a separate whole-task verdict identifying the tested candidate for acceptance.
Record completion only if both `finish` and `check` exit 0. A rejected finish leaves the
plan unchanged. If a stored verdict aliases an item report, `check` returns 3
and identifies the conflicting item.

In ordinary (non-Markdown) plans, evidence strings are references.
Relative paths start at the plan directory.
Comparison trims whitespace, normalizes path components and checks file identity
for existing aliases, including symlinks and hard links. A scheme starts with an
ASCII letter, followed by any ASCII letters, digits, `+`, `-` or `.` and a colon.
Thus `ci:run/42` is compared as text and `2026-12-27T18:30Z.xml` as a path.
Prefix a local filename that resembles a scheme with `./`, e.g. `./report:42.xml`.
This mode does not read report
contents or authenticate workers. A copy does not establish independent acceptance.

| Command after the path | Effect |
|---|---|
| `add ID RESULT CHECK WEIGHT [ID ...]` | Create an item with weight 1–100. Pass existing prerequisite IDs separately, e.g. `add Ship Release Approved 1 QA REV`. |
| `after ID [ID ...]` | Replace dependencies. Cycles are rejected. An empty list clears dependencies. |
| `priority ID P0` | Sort ready work by P0 through P9, then by ID. Default P5. |
| `start ID OWNER` | Assign ready work. Repeating the active owner returns the same token. Reassignment rotates it. |
| `verify ID TOKEN EVIDENCE` | Record a pass for this active attempt. |
| `block ID REASON`, `reopen ID REASON` | Pause work or return it to pending. Both invalidate dependent passes and assignments, as does a dependency change. |
| `retire ID REASON` | Permanently exclude the item from progress. Redirect live dependents first. |
| `batch` | Apply an array of write commands from stdin in order. All arguments are JSON strings. A rejected command cancels the entire batch. |
| `show` | Include the full checklist even in brief mode. |
| `start-final TESTER CANDIDATE STAGE` | In new Markdown plans, assign a whole-task review after verifying all live items. Each assignment replaces the previous attempt. |
| `finish PASS EVIDENCE` | Require at least one live item, all live items verified and separate acceptance evidence. New Markdown plans require a matching [JSON verdict file](session.md#final-acceptance). Priority changes preserve acceptance. Changes to scope, dependencies or item state clear both assignment and acceptance. |
| `check` | Exit 3 until finished. Read `next` for the next action (`data.next` in full output). |

Append `--brief` to omit the result envelope and, except for `show`, item details.
`stale` lists item IDs whose earlier results or tokens became invalid in this call.
`verified` and `total` count live items. The rounded percentage uses their weights
and stops at 99 until acceptance. At 99%, check whether all live items are
verified. If so, `next` asks for a separate report with `finish PASS EVIDENCE`.
Exit 0 means the command succeeded. Invalid
commands, unreadable plans and storage errors exit 2.

Plans and batches each allow 1 MiB and up to 1024 items or commands.
Arguments must contain non-whitespace text and fit in 4096 bytes. IDs allow
1–128 ASCII letters, digits, dots, underscores or hyphens. Reserve `--brief`
for the option and avoid a lone dash for owners and evidence.

Use ordinary paths without symlinks or `..`. Writers lock the parent directory
and replace the file atomically with owner-only permissions. Keep other writers
and secrets out of the directory. A checksum detects accidental edits.
Only dedicated agent-plan v1 files are supported. Existing documents and
other tools' plans are left untouched.

## Markdown output

Use [agent-session](session.md) to pin the tools for a fresh task. For standalone
use, run `agent-plan --markdown work.plan COMMAND` in a dedicated directory.
This selects a separate state format, a generated work.md, P1 on add and
shell-quoted lines for batch. Keep using the selected mode for the whole plan.
Markdown plans created in 0.5.0 use v2 and require [final acceptance](session.md#final-acceptance).
Use the plan directory for relative paths, except for `tasks/execution.plan`, which
uses the task root. Existing v1 plans retain their original reference-based behavior.
