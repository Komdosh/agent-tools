#!/bin/sh
# Use this runner's packaged binaries without contacting the release service.
set -eu
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/test home" PATH="$tmp:$PATH" FIXTURE="$PWD"
unset AGENT_TOOLS_PREFIX
VERSION=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)
export VERSION
cat >"$tmp/curl" <<'STUB'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
case "$2" in
/dev/null) printf 'https://github.com/Komdosh/agent-tools/releases/tag/v%s' "$VERSION" ;;
SHA256SUMS) cat "$FIXTURE"/agent-tools-*.sha256 >"$2" ;;
*.tar.gz)
	cp "$FIXTURE/$2" "$2"
	if [ "${CORRUPT:-}" = yes ]; then echo bad >>"$2"; fi
	;;
*) exit 2 ;;
esac
STUB
chmod +x "$tmp/curl"

bin="$HOME/.local/bin"
if CORRUPT=yes sh install.sh; then exit 1; fi
test ! -e "$bin/agent-check"
echo keep >"$bin/agent-session"
if sh install.sh; then exit 1; fi
test "$(cat "$bin/agent-session")" = keep
test ! -e "$bin/agent-check"
rm "$bin/agent-session"
sh install.sh
sh <install.sh
set -- "$bin"/agent-*
test "$#" = 11
for tool; do
	test "$("$tool" --version)" = "${tool##*/} $VERSION"
done
test -x "$HOME/.local/share/agent-tools/releases/v$VERSION/demo.sh"
