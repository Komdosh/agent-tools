# Agent Tools measurements

See [0.3.0 workflow commands](#030-workflow-commands) for the seven new tools.

## 0.2.0 evidence commands

Use the [driver](../tests/bench.py) with a verified [0.1.0 release](https://github.com/Komdosh/agent-tools/releases/tag/v0.1.0) in a separate directory.
Set BASELINE to the absolute directory containing those three binaries. Use Python 3.12 with
`tiktoken==0.14.0` for the comparison. The tokenizer may download its vocabulary on first use.
The CLI binaries themselves require no tokenizer or Python installation.

```sh
cargo build --release --locked
PATH="$PWD/target/release:$PATH" python3 tests/bench.py --baseline "$BASELINE"
```

Omit `--baseline` for the original 11-run benchmark without token counting.
Both modes use Git, jq and xmllint. Run with Python assertions enabled.
The table compares the released 0.1.0 binaries with a local 0.2.0 release build on
Darwin 27.3.0 arm64, Rust 1.93.1, Git 2.98.0, libxml 2.9.13, jq 1.8.2 and Python 3.12.0.

## Results

Each row uses the same inputs for 63 rounds. The driver rotates the order of old, full and brief
within each round. Time is median wall time including startup and captured output.
Wins count rounds where brief finished sooner than the old executable.
Tokens sum the invocation, stdout and stderr separately using o200k_base, with spaces between
arguments and no shell quoting. Paths and Git hashes vary. This measures text, excluding any
chat framing, model caching or follow-up calls.

| Task | Old ms | Full ms | Brief ms | Wins | Old → brief tokens | stdout + stderr bytes, old → brief |
|---|---:|---:|---:|---:|---:|---|
| JUnit, 10,000 cases | 11.307 | 8.729 | 8.600 | 62/63 | 143 → 72 | 363 + 55 → 186 + 0 |
| Dirty linked worktree | 42.967 | 31.298 | 30.922 | 60/63 | 185 → 110 | 491 + 0 → 268 + 0 |
| One deployment observation | 5.408 | 5.522 | 5.320 | 36/63 | 217 → 69 | 691 + 57 → 214 + 0 |
| Deployment and 511 CI observations | 7.114 | 6.243 | 5.949 | 56/63 | 39,578 → 73 | 111,829 + 57 → 228 + 0 |

All full responses matched the old stdout and stderr byte for byte. All exit codes matched the
expected decisions, including in brief mode. Output-only tokens fell from 136 to 63, 180 to 103,
201 to 51 and 39,562 to 55 respectively. The single-observation time difference is too small
and variable to claim a reliable speedup. Full output for that case was slightly slower.
Timings are observations on one machine and are never CI thresholds.

## What was checked

- A 348,956-byte XML report contains one failure, t7011. The parser walks siblings without stacking the whole suite, interns suite names and checks duplicates with a hash set. Counts, retries and failure locators are still checked.
- The detached linked checkout has one staged file also edited after staging and one untracked file. Standard layouts avoid a redundant Git process. Git still checks configuration before reading status. Unusual layouts use Git to resolve the common directory.
- Four JSON files (1,570 bytes in the small run) describe matching tests and a healthy deployment of a different image. The larger observations file is 90,643 bytes. All 511 extra CI observations are required to be evaluated. Brief mode records exceptions without expanding every passing record. A regression test also puts a conflicting failure in the final slot.
- The original narrow commands took 18.95 ms for two XPath queries (20 output bytes), 19.30 ms for Git status and root (274 bytes), 15.10 ms for two jq checks (10 bytes) and 7.76 ms for combined jq (19 bytes). Those comparisons use 11 runs. Git remains faster for the narrower question. XPath and jq emit less text but rely on known input shapes and do not perform the same validation.

For the earlier measurements see the [0.1.0 benchmark](https://github.com/Komdosh/agent-tools/blob/v0.1.0/docs/benchmarks.md).

## 0.3.0 workflow commands

Run `python3 tests/workflow_bench.py target/release` from the repository after a locked
release build. The [driver](../tests/workflow_bench.py) uses a disposable checkout, a
single-file skill and a synthetic passing report. It checks exits, counts and stage
results. These macOS arm64 medians include process startup and captured output over
21 trials after two warmups per command. Sizes depend on paths.

| Operation | ms | stdout bytes |
|---|---:|---:|
| Doctor, three evidence tools | 9.86 | 637 |
| Workspace, named skill | 5.65 | 217 |
| Lock status, idle | 4.47 | 39 |
| Pin, verify existing pair | 8.03 | 189 |
| Skills, check unchanged copy | 4.44 | 63 |
| Plan, 50 pending items | 4.53 | 6404 |
| Same plan, brief | 4.35 | 402 |
| Combined check, 1000 cases | 37.19 | 102 |

Both plan checks returned incomplete. Brief mode saved 94% of stdout by leaving
item details on disk. Use show to inspect those details. These numbers measure
individual commands and exclude time spent running the actual tests or reviewing evidence.

## 0.4.0 Markdown sessions

Run `python3 tests/markdown_bench.py target/release/agent-session` after a
release build. Median wall time in ms over 21 processes per action after two
warmups on macOS arm64 with Rust 1.93.1. Each write toggles priority and each
show checks the complete row count and updated priority. These local measurements
interleaved the new command with a previous local Python adapter around 0.3.0
and a standalone Python checklist. Neither baseline shipped in the public archive.

| Rows | Prior adapter show / write | Standalone show / write | Native session show / write |
|---|---|---|---|
| 1 | 74.8 / 83.9 | 49.8 / 50.3 | 22.5 / 31.6 |
| 50 | 74.0 / 84.4 | 50.2 / 50.7 | 21.9 / 31.4 |
| 250 | 76.0 / 86.8 | 50.8 / 52.6 | 22.1 / 32.1 |

This includes pin checks and locking. Results depend on filesystem latency.

## 0.4.0 context cost

The [README comparison](../README.md#how-much-context-does-it-save) uses **full and brief from the same v0.4.0 release**. Repeat the 63-round evidence benchmark above with the v0.4.0 binaries first on PATH and v0.1.0 as the reference. Compare the `total_tokens` column for the full and brief rows. The measured environment was Darwin arm64, Python 3.12.0, Git 2.98.0 and tiktoken 0.14.0 with o200k_base.

The 512-observation case produced 43,658 output tokens in full mode and 55 in brief mode. The rest were command arguments. Generated identifiers and paths can change the exact counts. Full output retains the provenance needed for an audit.
