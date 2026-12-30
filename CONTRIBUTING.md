# Propose a tool or fix

Describe a problem that recurred in independent development sessions.
Supply an original synthetic reproduction, a correct existing command, expected JSON and exit code,
and a measurable improvement in steps, bytes, time or correctness.
Include a negative case as a permanent regression test. Keep private code, logs, credentials,
real customer data and internal infrastructure out of the repository.

Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
`cargo test --locked` and the README demo. Use disposable fixtures.
Report slower results too. Original contributions are MIT licensed.

## Release from main

Wait for the latest push to `main` to pass [CI](.github/workflows/ci.yml) on all four hosts.
Check that `release-<run ID>-<attempt>` is available for that successful attempt.
Tag that commit `v<package version>` from `Cargo.toml` while it is still the tip of `main`.
The tag workflow verifies and attests the four archives, then publishes them with
`SHA256SUMS`. Pull requests and manual runs test all hosts without publishing.

Before retrying, check for an existing release and reconcile any uploaded assets.

- If the bundle is missing or invalid, rerun `verify` on the original `main` push
  when all four native artifacts are intact and trusted. Otherwise rerun all jobs.
- After a new successful `main` attempt, rerun the entire tag workflow including
  `source` to select that attempt. Only retry if both refs still match and the
  release is unpublished.
- If reruns are unavailable or the [30-day window](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)
  has passed, use a fresh approved push to `main`. If a tag already exists, choose
  a new version and tag. Never move an existing tag.

Run `bash tests/release.sh` offline with yq v4, jq, Python 3.11+, shasum and sha256sum.
