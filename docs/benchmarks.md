# What does one command save?

Reproduce with `cargo build --release --locked` and
`PATH="$PWD/target/release:$PATH" python3 tests/bench.py`.
The [driver](../tests/bench.py) generates disposable inputs and lists the exact argument vectors.
It times 11 invocations of each workflow, checks the answers on every run and reports median elapsed milliseconds.
Setup and validation are outside the timer. Argument bytes count a space between arguments and exclude shell quoting.
Output sizes are bytes per run. They approximate context volume, not token cost.

Darwin 27.3.0 arm64, Rust 1.93.1, Git 2.98.0, libxml 2.9.13, jq 1.8.2, Python 3.14.11.
Temporary path lengths and timings vary. No timing threshold runs in CI.

| Workflow | Commands | Argument bytes | stdout | stderr | Median ms | Wrong answers |
|---|---:|---:|---:|---:|---:|---:|
| Two XPath queries | 2 | 90 | 20 | 0 | 20.71 | 0 |
| agent-test-results | 1 | 34 | 363 | 55 | 12.31 | 0 |
| Git status and root | 2 | 117 | 274 | 0 | 27.91 | 0 |
| agent-context | 1 | 27 | 491 | 0 | 47.92 | 0 |
| Separate jq checks | 2 | 426 | 10 | 0 | 15.88 | 0 |
| Combined jq expression | 1 | 417 | 19 | 0 | 7.20 | 0 |
| agent-evidence | 1 | 85 | 691 | 57 | 4.82 | 0 |

- The 348,956-byte XML file has 10,000 cases. Only t7011 fails. The reader locates it with a byte offset and records the file digest.
- The detached linked checkout has one staged file also edited after staging and one untracked file. Git returns the same root, revision and change information faster. The agent command also inspects local config, worktree ownership and instruction paths.
- Four JSON files (1,570 bytes) describe matching tests and a healthy deployment of a different image. The two jq booleans mean tests match and digest differs. The CLI reports an unverified criterion and identifies the mismatch. Combining the jq checks also takes one command but requires the caller to encode the policy.

These narrow baselines assume the generated input shapes. A saved script can collapse multiple steps to one.
The CLIs shorten invocations and carry reusable validation. **All three emit more bytes than the focused queries.**
Reading raw XML or all four JSON files costs more than their summaries.
There were zero false passes in the measured negatives. Run `cargo test --locked` for the broader negative corpus.
