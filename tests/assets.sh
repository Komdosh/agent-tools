#!/usr/bin/env bash
set -euo pipefail
for target in {x86_64,aarch64}-{unknown-linux-gnu,apple-darwin}; do
	archive=agent-tools-$target.tar.gz
	test -s "$archive"
	shasum -a 256 "$archive" | cmp - "agent-tools-$target.sha256"
done
test "$(find . -maxdepth 1 -name '*.tar.gz' | wc -l)" -eq 4
shasum -a 256 ./*.tar.gz | sed 's|  \./|  |' >SHA256SUMS
