# agent-lock

Coordinate cooperating processes on one host. Use a new dedicated directory under a trusted
parent on a local filesystem. Each participant uses the **same** path and an explicit, unique
session identifier. The tool creates the directory with mode 0700. Keep it private and stable.
Owner labels identify cooperating callers and provide no authentication. Keys are exact,
case-sensitive UTF-8 strings. Agree on the same names before starting.

```sh
store=$(mktemp -d)
agent-lock --store "$store" --owner build-1 claim cache output
agent-lock --store "$store" status
agent-lock --store "$store" --owner build-1 release cache output
agent-lock --store "$store" --owner build-2 run --wait 10 output -- printf '%s\n' ready
agent-lock --store "$store" queue
```

- Claim and release each change all requested keys together. Duplicate keys collapse.
  A second claim on an occupied key is busy even for the same owner.
- Claim and run try once by default. A positive integer `--wait SECONDS` sets an acquisition
  deadline, including registry contention. Earlier queued requests take precedence on any
  overlapping key. Disjoint requests can proceed. A blocked owner already holding a key
  returns busy immediately to avoid deadlock. Ask for the full set in one call.
- Status reports held groups and live waiters. Queue reports only waiters. The PID belongs
  to the requesting process. Stopped waiters lose their place on exit. Held keys never
  expire. A terminated supervisor can leave a running child. Verify that work has stopped
  before manually releasing with the original owner. Never delete or replace a live store.
- Run starts the given executable directly and waits for that child. Keep work in the foreground.
  After normal completion, child failure or spawn failure, run releases its keys.
  While the supervisor is active, manual release of those keys fails.
- Commands print JSON with `status` of `pass` (0), `busy` (1) or `invalid` (2, including
  storage errors). Once a child starts, run forwards its streams and returns its exit code
  or 128 plus its signal number. A supervision or storage failure can instead return 2.
  Inspect status after an interruption or I/O error.
