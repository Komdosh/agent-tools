# Reading reports

Run `agent-test-results --input module/test-results --input other/test-results --limit 5`.
Directories select XML recursively. Give explicit task directories to exclude unrelated builds.
The reader never runs tests or clears previous output.

The CLI accepts 64 option/value pairs. Each `--input`, `--run-manifest`, `--expected-cases` and
`--limit` consumes one pair. With a manifest, the 64th input exceeds the limit.
Input numbers count `--input` arguments from one in command order. Source numbers
refer to the deduplicated files sorted by path. Diagnostics omit file names.

For Gradle, pass each task's XML directory and retain **every expected XML file**
and its SHA-256 in the [run manifest](#binding-reports-to-a-run). Run from the
same checkout root used for the manifest. For example, with 121 reports across
two modules, these commands each use three pairs for the report reader.

```sh
agent-test-results --run-manifest run.json \
  --input app/build/test-results/test --input lib/build/test-results/test
agent-check "$fresh_output" criteria.json observations.json run.json \
  app/build/test-results/test lib/build/test-results/test
```

Choose a fresh output directory outside the checkout for [agent-check](workflow.md#agent-check).
It saves the reader's warnings in `tests.json` and its exit code in `tests.exit`.
For [exact JUnit coverage](#check-exact-junit-coverage), use
`agent-check --expected-cases cases.json "$fresh_output" criteria.json observations.json run.json app/reports`.
The optional `--expected-cases FILE` before the output directory consumes one
additional reader pair, leaving room for 62 report inputs with a manifest.

## Counts and failures

JUnit input uses UTF-8 XML with a `testsuite` or `testsuites` root. Each testcase counts
once toward its suite and all ancestor declarations. The global total counts each case once.
Failures and errors both increase `failed`. Each embedded `flakyFailure`, `flakyError`,
`rerunFailure` or `rerunError` adds a failed attempt to the global total, even if the
final attempt passed. Suite declarations describe final case outcomes.
The reader checks `status`, `result` and `outcome` on cases and suites. Unknown
values and contradictions invalidate the report. When a suite declares both
`disabled` and `skipped`, disabled cases need an explicit `disabled` outcome
and count separately. The public `skipped` total includes both groups.

Repeated paths count once. For JUnit, hard links and case variants that resolve
to the same device and inode also count once. The first path in sorted order
identifies that report. A manifest listing two such paths as separate shards
cannot match. Distinct files count separately even if their bytes are identical.
Within a file, repeated suite, class and case name combinations can
be retries or duplicates. Both records count and a warning prevents a clean pass.
Parameter suffixes remain part of the name.

Failures reference one-based source IDs in sorted path order. Match the SHA-256
against the original bytes with `shasum -a 256`. The XML locator is a zero-based byte
offset to the testcase or retry element. The first 10 failures appear by default.
Set `--limit` from 0 to 100. The `omitted` field counts remaining failures.
File names, logs, stack traces and assertion text stay out of the result. Review test,
class and suite labels (first 128 characters each) before sharing.

Invalid reports take precedence over known failures, which take precedence over missing
evidence. Counts can be partial whenever the reader reports a gap. Empty reports and
runs without any executed case cannot pass. Use stable local inputs during collection.
Symlinks and parent traversals are rejected. Limits include 16 MiB per file, 128 MiB
per run, 512 files, 10,000 filesystem entries, 32 directory levels, 500,000 XML nodes
per file and 64 nested suites.

## Group failures before rebuilding

```sh
agent-test-results --input app/reports --input lib/reports --diagnostics --brief
```

With `--diagnostics`, the reader groups every observed failed attempt across the
selected reports, including retries and failures beyond `--limit`. The switch
uses no option/value pair. For example, two timeouts and an assertion produce
exit 1 and this array in `diagnostics` (full output uses `data.diagnostics`).

```json
[
  {"category":"timeout","count":2,"source":1,"locator":11},
  {"category":"assertion","count":1,"source":2,"locator":94}
]
```

Groups appear in encounter order. Each points to its first example using the
usual failure coordinates. Check that example in the original report, then
review the other failures before deciding which fixes to test together.
A category alone cannot establish a shared cause or justify skipping checks.

The reader recognizes common JUnit exception names in the `type` attribute
and returns fixed categories (`assertion`, `timeout`, `connection`, `dependency`,
`null_reference`, `out_of_memory`). Other failures use the outcome kind, such
as `error`, `flakyFailure` or `XCTest`. The reader never copies the exception
type or message into a group. With no failures the array is empty. The failure
list, warnings, provenance and exit rules stay the same.

## Binding reports to a run

In the trusted test workflow, capture the revision and unique run ID at startup.
Write the expected paths and digests immediately after the test task finishes.
This example uses one required file and shell variables set by the build.

```sh
set -eu
hash=$(shasum -a 256 report.xml | cut -d ' ' -f1)
jq -n --arg id "$RUN_ID" --arg revision "$REVISION" --arg hash "$hash" \
  '{run_id:$id,revision:$revision,task:"test",reports:[{path:"report.xml",sha256:$hash}]}' >run.json
agent-test-results --input report.xml --run-manifest run.json
```

All paths in the manifest are relative to the invocation directory. Provide every
expected shard, independent of which reports exist. The reader matches the complete
set and each digest. Missing or unmatched bindings yield null provenance. A standalone
report also has null provenance. A match proves byte identity given a trusted manifest.
Check the recorded run, task and revision against independent requirements to catch
replays. These identifiers appear in the output, so keep secrets out of them.
To record hashes of the files under test, see the optional manifest
[`inputs` list](workflow.md#bind-tested-inputs).

## Check exact JUnit coverage

For a split run or targeted retry, use one inventory per task and execution.
Before starting, freeze the selected cases from trusted runner discovery or
an independent test plan. For example, for two planned cases, set a unique
`RUN_ID` and the full checkout `REVISION`, then write the inventory.

```sh
jq -n --arg id "$RUN_ID" --arg revision "$REVISION" \
  '{run_id:$id,revision:$revision,task:"test",
    cases:[["Shop","Cart","add[1]"],["Shop","Cart","add[2]"]]}' >cases.json
```

Each triple contains the immediate suite name, classname and case name,
including parameters. Use empty strings for absent suite and class names.
Use 1–100,000 distinct triples, at most 4096 bytes per label and 16 MiB per file.
If the triples cannot uniquely identify the planned tests, separate tasks
or verify with the runner's native identities.

Use fresh, isolated report output. Keep the runner log and exit. Collect
[the run manifest](#binding-reports-to-a-run) in the trusted workflow.
Never infer the plan or freshness from leftovers. A stale report deliberately
included in a new manifest can look current.

```sh
rc=0
agent-test-results --input report.xml --run-manifest run.json \
  --expected-cases cases.json --diagnostics >result.json || rc=$?
printf '%s\n' "$rc" >reader.exit
```

`data.coverage` binds the inventory's SHA-256 and expected count. Its
`failed`, `skipped` and `missing` arrays are zero-based inventory indexes,
independent of `--limit`. Any failed attempt puts that case in `failed`.
Missing or skipped cases prevent exit 0. A failure still takes priority
(exit 1). A run, task, revision, file or digest mismatch, malformed input,
unexpected identity or duplicate across reports prevents coverage output.
Without coverage, resolve the ambiguity before giving credit.

With `--brief`, each of `coverage.failed`, `coverage.skipped` and
`coverage.missing` gives the total `count`, a `sample` of the first five
indexes or fewer, and the number `omitted` from that sample. This sample
size is independent of the failure display limit. For example, to read
the next five missing indexes from the full result saved above, run

```sh
jq -e '.data.coverage.missing[5:10]' result.json
```

Always use the full result for retries.

Suppose one independent case failed because a prerequisite was unavailable.
Confirm the cause and isolation first. On the same inputs, use a fresh run ID
and derive exactly the outstanding cases **before** the retry.

```sh
jq -e --arg id "$RETRY_ID" --arg hash "$(shasum -a 256 cases.json | cut -d ' ' -f1)" \
  --slurpfile first result.json '
  $first[0].data.coverage as $c
  | select(.run_id != $id and $id != "" and $c.sha256 == $hash)
  | .run_id = $id
  | .cases = [($c.failed + $c.skipped + $c.missing)[] as $i | .cases[$i]]
  | select(.cases | length > 0)' cases.json >retry-cases.json
```

Require this command to succeed, then run that selection. Repeat the reader
with the retry inventory, new manifest and fresh outputs, keeping both originals.
Require runner and reader exit 0 on the retry. This covers the original set
only when the first run's remaining passes are trustworthy and independent.
Keep both verdicts and the reason for reuse. Never turn this into a single
passing run or a different revision's [handoff](workflow.md#agent-check).
Review changed inputs, shared failures and mandatory gates separately.

## XCTest

Provide an explicit JSON export on any supported platform. With Xcode selected on macOS,
either command reads the same test tree.

```sh
xcrun xcresulttool get test-results tests --path shop.xcresult >shop.json
agent-test-results --input shop.json
agent-test-results --input shop.xcresult
```

The adapter uses the selected tool's default export, tested with Xcode 27.3 and
schema 0.5.0. An unavailable adapter or unreadable bundle yields incomplete evidence.
For reproducible manifests, collect the exported JSON and hash that file. A bundle's
reported digest also covers the export. Never pass a bundle obtained from an untrusted
source to Xcode.

The portable reader expects a top-level `testNodes` array. Nodes have a `name`,
`nodeType` and optional `children` array. A `Test Case` requires a `result` of
`Passed`, `Expected Failure` (counted as passed), `Skipped` or `Failed`. The locator
counts test cases in depth-first order from zero. Export repetitions separately for
a complete result. For example, this export produces one failure.

```json
{"testNodes":[{"name":"ShopTests","nodeType":"Test Suite","children":[{"name":"testBusy()","nodeType":"Test Case","result":"Failed"}]}]}
```

Run `bash tests/xctest.sh target/debug/agent-test-results` after building on macOS
with Xcode and jq to exercise both entry points against a temporary Swift package.
