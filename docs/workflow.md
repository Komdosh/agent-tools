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
common memory, archive or policy candidates. Read applicable policies separately.
This command returns paths only. It never interprets restrictions or runs discovered code.
Exit 0 means matches, 3 means no matches or incomplete discovery, 2 means invalid input.

## agent-check

```sh
agent-check ../audit criteria.json checks.json run.json report.xml
```

Run at the checkout root with a fresh output directory under an existing trusted
parent outside the checkout. Install all binaries together. The command runs
[context](context.md) and [report parsing](reports.md) concurrently, then passes the
full records to [evidence evaluation](evidence.md). Supply report paths or
[Gradle task directories](reports.md) relative to the checkout, matching every
file in the trusted manifest. Use stable inputs.
See the [demo](../examples/demo.sh) for an offline example.

The private directory contains context, tests and evidence files with suffixes
`.json`, `.stderr` and `.exit`. Evidence is brief. Exit files record child codes
or -1 when no code was available. Read the short decision on stdout. If a stage
is invalid or takes precedence, inspect the individual records. Combined exit
priority is invalid (2), failed (1), incomplete (3), pass (0). Invocation or I/O
errors may leave partial records and diagnostics on stderr.

### Hand off a passing check

On exit 0, send QA the path to the private output directory. From any directory
on the same trusted host, run the following with the actual path.

```sh
agent-check --verify /absolute/path/to/audit
```

The generated `handoff.json` records the checkout root and original criteria,
observations, run manifest and report arguments. SHA-256 binds those paths,
the three input documents and all nine stage files. The trusted manifest
binds the individual reports. Verification rechecks the full checkout record,
report set, digests and decision with the adjacent tools at the original root.
It checks revision, run ID and task even when a test criterion was waived.
It prints the original brief decision on success. A stale, missing or invalid
handoff exits 2 with a diagnostic. Preserve the originals and collect fresh
evidence in a new directory when needed.

Use stable inputs, the same tools and trusted handoffs only. Hashes detect drift.
They cannot authenticate the producer. Verification leaves the records untouched
and never runs a test command from the handoff. Preserve dirty changes separately
because checkout counts alone cannot identify their contents.

These tools inspect records. Preserve runner exits and logs, reconcile retries,
check local changes and verify live results separately. Never manufacture a run
manifest after the fact. Check the original XML and runner log if a suite reports
more cases than it emits, for example when subtests are counted separately.
