#!/usr/bin/env bash
# Exercise the tag checks without credentials, network access or a release.
set -euo pipefail
export LC_ALL=C
root=$PWD
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
test "$(yq -r '.jobs.native.if' .github/workflows/ci.yml)" = "github.event_name != 'push' || github.ref == 'refs/heads/main'"
for step in version source assets; do
	yq -er ".jobs[].steps[] | select(.id == \"$step\") | .run" .github/workflows/ci.yml >"$work/$step"
done

reject() {
	if bash "$work/$1" >/dev/null 2>&1; then
		echo "Accepted $2" >&2
		exit 1
	fi
}

export GITHUB_REPOSITORY=example/tools GITHUB_REF=refs/tags/v1.2.3 GITHUB_SHA=abc
export GITHUB_OUTPUT="$work/output" RUNS="$work/runs"
gh() {
	case "$2" in
	"repos/$GITHUB_REPOSITORY/contents/Cargo.toml?ref=$GITHUB_SHA") printf '[package]\nversion = "1.2.3"\n' ;;
	"repos/$GITHUB_REPOSITORY/commits/refs/heads/main") echo "${MAIN_SHA-$GITHUB_SHA}" ;;
	"repos/$GITHUB_REPOSITORY/commits/$GITHUB_REF") echo "${TAG_SHA-$GITHUB_SHA}" ;;
	"repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=$GITHUB_SHA&per_page=1") cat "$RUNS" ;;
	*) return 2 ;;
	esac
}
export -f gh
bash "$work/version"
GITHUB_REF=refs/tags/v1.2.4 reject version "wrong version"

jq -n '{id:42, run_attempt:2, event:"push", path:".github/workflows/ci.yml",
	head_branch:"main", head_sha:"abc", status:"completed", conclusion:"success",
	repository:{full_name:"example/tools"}, head_repository:{full_name:"example/tools"}
} as $run | {workflow_runs:[$run, $run]}' >"$RUNS"
bash "$work/source"
printf 'run_id=42\nattempt=2\n' | cmp - "$GITHUB_OUTPUT"
EXPECTED_ID=42 EXPECTED_ATTEMPT=2 bash "$work/source"
EXPECTED_ID=41 reject source "changed run"
EXPECTED_ATTEMPT=1 reject source "changed attempt"
MAIN_SHA=def reject source "moved main"
TAG_SHA=def reject source "moved tag"
cp "$RUNS" "$work/success"
for change in '.event="workflow_dispatch"' '.event="pull_request"' '.head_repository.full_name="fork/tools"' \
	'.path="other.yml"' '.head_branch="other"' '.head_sha="def"' '.status="queued"' '.conclusion="failure"' '.run_attempt=null'; do
	jq ".workflow_runs[0] |= ($change)" "$work/success" >"$RUNS"
	reject source "$change with an older passing run"
done

mkdir "$work/dist"
cd "$work/dist"
for target in {x86_64,aarch64}-{unknown-linux-gnu,apple-darwin}; do
	echo "$target" >"agent-tools-$target.tar.gz"
	shasum -a 256 "agent-tools-$target.tar.gz" >"agent-tools-$target.sha256"
done
"$root/tests/assets.sh"
rm ./*.sha256
bash "$work/assets"
touch .extra
reject assets "unexpected hidden file"
rm .extra
mv SHA256SUMS ../manifest
ln -s ../manifest SHA256SUMS
reject assets "symlinked SHA256SUMS"
rm SHA256SUMS
mv ../manifest SHA256SUMS
echo changed >>agent-tools-aarch64-apple-darwin.tar.gz
reject assets "modified archive"
