#!/usr/bin/env bash
set -euo pipefail
version=$(cargo pkgid --locked | sed 's/.*[#@]//')
if [[ ${GITHUB_REF:-} == refs/tags/* && $GITHUB_REF != "refs/tags/v$version" ]]; then
	echo "Tag does not match package version" >&2
	exit 2
fi
host=$(rustc -vV | sed -n 's/^host: //p')
[[ $host == "$1" ]]
cargo build --release --locked
name=agent-tools-$host
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/$name"
cp target/release/agent-{test-results,context,evidence,doctor,check,workspace,lock,plan,skills,pin,session} LICENSE INSTALL.md examples/demo.sh "$work/$name"
cargo metadata --locked --format-version 1 --offline --filter-platform "$host" >"$work/meta.json"
cargo tree --locked -e normal --prefix none | cut -d' ' -f1 | sort -u | while read -r crate; do
	[[ $crate != agent-tools ]] || continue
	manifest=$(jq -er --arg n "$crate" '.packages[] | select(.name==$n) | .manifest_path' "$work/meta.json")
	dir=$(dirname "$manifest")
	echo "=== $(basename "$dir") ==="
	if [[ -f $dir/LICENSE-MIT ]]; then cat "$dir/LICENSE-MIT"; else cat "$dir/LICENSE"; fi
	if [[ $crate == unicode-ident ]]; then cat "$dir/LICENSE-UNICODE"; fi
	echo
done >"$work/$name/NOTICES"
export COPYFILE_DISABLE=1
tar -czf "$name.tar.gz" -C "$work" "$name"
shasum -a 256 "$name.tar.gz" >"$name.sha256"
shasum -a 256 -c "$name.sha256"
mkdir "$work/extracted"
tar -xzf "$name.tar.gz" -C "$work/extracted"
cd "$work/extracted/$name"
test "$(find . -maxdepth 1 -type f -name 'agent-*' | wc -l)" -eq 11
for tool in agent-*; do
	[[ -x $tool && $(./"$tool" --version) == "$tool $version" ]]
done
for file in NOTICES LICENSE INSTALL.md; do test -s "$file"; done
PATH="$PWD:$PATH" ./demo.sh
