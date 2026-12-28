# Inspect the environment and collect evidence

## agent-doctor

```sh
agent-doctor --task evidence --compact --strict
agent-doctor --profile core
```

Choose one topic with `--task` or one inventory with `--profile`.
Topics cover search, data, diff, k8s, http, lint, logs, bench, watch, ios and evidence.
Profiles are core (default), ios, infra and all. Use `--compact` for one line of JSON.
Read each tool's status, location, numeric version and usage hint when available.
An unfamiliar version format returns unknown. A failed or timed out probe is unavailable.
Exit 0 means the inventory ran. With `--strict`, any missing or unsuccessful probe
returns 1. Invalid arguments return 2.

Run only with trusted tools in absolute PATH entries. Evidence probes use adjacent
binaries. The command runs up to four version probes concurrently with a minimal
environment and a per-process deadline (`--timeout` in seconds from 1 to 15, default 2).
It does not check connectivity or credentials. A version cannot prove service health.

## agent-workspace

```sh
agent-workspace --cwd . --brief
agent-workspace /build --cwd module --root . --brief
```

Find instruction files, skill and command directories from the starting directory
up to the nearest Git checkout. Outside Git the default is the starting directory only.
Set an explicit ancestor with `--root` to include an umbrella. For linked worktrees,
inspect the source checkout separately if its policies also apply.
A name (optional leading slash or dollar sign) looks up SKILL.md under .agents,
.claude or .codex skills and Markdown commands or prompts under .claude or .codex.
Use one of `--memory`, `--archive` or `--denials` instead of a name to locate
common memory, archive or policy candidates. Both default discovery and `--denials`
include `AGENTS.override.md` before `AGENTS.md` in the same directory.
Read applicable policies separately.
This command returns paths only. It never interprets restrictions or runs discovered code.
Exit 0 means matches, 3 means no matches or incomplete discovery, 2 means invalid input.

## agent-check

```sh
agent-check ../audit criteria.json checks.json run.json report.xml
# For an independently planned JUnit selection
agent-check --expected-cases cases.json ../exact criteria.json checks.json run.json report.xml
# For a required check with the original command outcome
agent-check --require-runner --runner-result runner.json --expected-cases cases.json \
  ../bound criteria.json checks.json run.json report.xml
```

Run at the checkout root with a fresh output directory under an existing trusted
parent outside the checkout. Install all binaries together. The command runs
[context](context.md) and [report parsing](reports.md) concurrently, then passes the
full records to [evidence evaluation](evidence.md). Supply report paths or
[Gradle task directories](reports.md) relative to the checkout, matching every
file in the trusted manifest. Use stable inputs.
Use [the expected case inventory](reports.md#check-exact-junit-coverage) when every
selected test must run. The report reader checks it on both collection and replay.
Missing or skipped cases prevent a passing handoff. Inspect the complete indexes
in `tests.json`. See the [demo](../examples/demo.sh) for an offline example.

The private directory contains context, tests and evidence files with suffixes
`.json`, `.stderr` and `.exit`. Evidence is brief. Exit files record child codes
or -1 when no code was available. Read the short decision on stdout. If a stage
is invalid or takes precedence, inspect the individual records. Combined exit
priority is invalid (2), failed (1), incomplete (3), pass (0). Invocation or I/O
errors may leave partial records and diagnostics on stderr. Before a successful
handoff, the checkout revision and the reported revision, run ID and task must
match the criteria, even if tests were waived. A mismatch at this final check
exits 2 without creating `handoff.json`.

### Bind tested inputs

For a checkout with local edits, include the files that affect the test in
the run manifest. Hash the bytes **before** starting the runner. For example,
given a trusted workflow that sets `RUN_ID` and `REVISION`, capture a source
file and keep its digest until the runner has produced a fresh report.

```sh
set -eu
input=$(shasum -a 256 src/app.rs)
# Run the selected tests here. Keep the runner exit and original reports.
report=$(shasum -a 256 report.xml)
jq -n --arg id "$RUN_ID" --arg revision "$REVISION" \
  --arg input "${input%% *}" --arg report "${report%% *}" \
  '{run_id:$id,revision:$revision,task:"test",
    inputs:[{path:"src/app.rs",sha256:$input}],
    reports:[{path:"report.xml",sha256:$report}]}' >run.json
```

The optional `inputs` array accepts 1–512 distinct relative file paths, up to
16 MiB per file and 128 MiB total, separate from the report budget. Symlinks,
absolute paths and parent traversal are invalid. The reader rehashes each
listed file during collection and verification. A missing or changed file
leaves provenance unconfirmed. Matched results include `input_count` and
`manifest_sha256` in provenance. No file names or contents enter that result.

Only listed files are checked. Include relevant fixtures and build settings.
Keep inputs stable throughout the run. A digest cannot show which files the
runner opened, or detect temporary changes that were later undone.

### Bind the runner result

Give each invocation a unique `run_id` before launch. Have the trusted runner
write a final JSON object (up to 16 KiB) after the command exits. Here is a
successful result.

```json
{"run_id":"build-31","exit":0,"expected_exit":0,"timeout":null}
```

All four fields are required. The ID must match the criteria and run manifest.
Both exit codes are integers from 0 through 255. Use a nonempty string to
identify a timeout and `null` otherwise. A nonzero exit, a nonzero expected
exit or any timeout fails the check (exit 1), even with passing or waived tests.
Keep expected failures separate and inspect the original symptom.

The only optional field is `sources`, an array of 1–8 objects with a distinct
sibling file name in `path` and its lowercase SHA-256 digest in `sha256`.
Use regular files up to 16 MiB each, without symlinks or directory components.
The runner must reconcile these records before issuing the result. The checker
compares their bytes on collection and replay. The two job sources described
below also undergo a consistency check.

Pass the original path with `--runner-result FILE`. The checker saves an
exact private copy in `OUT/runner-result.json` and binds its digest and original
path to a successful handoff. Preserve the file and any sources in place.
Missing or invalid records, changed bytes and mismatched IDs prevent a handoff.
Add `--require-runner` at collection and verification to reject unbound
evidence (exit 2). Without this flag, older handoffs remain readable and
a successful unbound check warns on stderr to verify the exit manually.
A bound handoff always rechecks the runner, even without the flag.

### Require original job records

For a job that emits `events` and `metrics.json`, use `--require-job` at
both steps. This implies `--require-runner` and requires both source entries.
Naming either file in `sources` also triggers the paired consistency check,
even without the flag. Keep the flag in the required workflow so that removing
both entries cannot turn a job result into a standalone result.

```sh
agent-check --require-job --runner-result runner.json --expected-cases cases.json \
  ../job-audit criteria.json checks.json run.json report.xml
agent-check --verify ../job-audit --require-job
```

Each UTF-8 line in `events` ends in LF and contains a numeric timestamp,
phase and value separated by tabs. Begin with `submitted` (`job`), `expect_exit`
and `run_id` in order. Optional queue phases are `wait`, `acquired`, `blocked`
and `rerouted`. A successful job needs one `start`. A timeout, if any, is
`queue_timeout` before start or `execution_timeout` after start. Finish with
a single `exit`. The ID, expected exit, actual exit and timeout must match
the runner result. The metrics object must agree on `exit`, `expected_exit`,
`timeout` and, if present, `run_id`. A reported `execution_s` must be a
nonnegative number on success. Missing or contradictory job records exit 2.

### Hand off a passing check

On exit 0, send QA the path to the private output directory. From any directory
on the same trusted host, run the following with the actual path.

```sh
agent-check --verify /absolute/path/to/bound --require-runner
```

The generated `handoff.json` records the checkout root and original criteria,
observations, run manifest, optional case inventory and report arguments.
SHA-256 binds those paths, input documents and all nine stage files. The
trusted manifest binds individual reports and any listed inputs.
Verification rechecks the full checkout record,
report set, digests and decision with the adjacent tools at the original root.
It checks revision, run ID and task even when a test criterion was waived.
It prints the original brief decision on success. A stale, missing or invalid
handoff exits 2 with a diagnostic. When possible, stderr identifies a changed
checkout field or the first mismatched tested input or report by its escaped
relative path (up to 160 characters). For a changed report set or an XCTest
bundle, inspect the original manifest and report list. Preserve the originals
and collect fresh evidence in a new directory when needed.

Use stable inputs, the same tools and trusted handoffs only. Hashes detect drift.
They cannot authenticate the producer. Verification leaves the records untouched
and never runs a test command from the handoff. Preserve dirty changes separately
because checkout counts alone cannot identify their contents.

These tools inspect records. Preserve runner exits and logs, reconcile retries,
check local changes and verify live results separately. Never manufacture a run
manifest after the fact. Check the original XML and runner log if a suite reports
more cases than it emits, for example when subtests are counted separately.
