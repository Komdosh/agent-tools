#!/bin/sh
# Use this runner's packaged binaries without contacting the release service.
set -eu
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/test home" PATH="$tmp:$PATH" FIXTURE="$PWD"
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

export AGENT_TOOLS_PREFIX="$HOME/preview"
bin="$AGENT_TOOLS_PREFIX/bin"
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
test -x "$AGENT_TOOLS_PREFIX/share/agent-tools/releases/v$VERSION/demo.sh"

# Recreate the direct links used before the installer supported upgrades.
unset AGENT_TOOLS_PREFIX
bin=$HOME/.local/bin
share=$HOME/.local/share/agent-tools
old=$share/releases/v0.4.0
mkdir -p "$old" "$bin"
echo keep >"$HOME/.profile"
for tool; do
	name=${tool##*/}
	printf '#!/bin/sh\necho "%s 0.4.0"\n' "$name" >"$old/$name"
	chmod +x "$old/$name"
	ln -s "$old/$name" "$bin/$name"
done

if CORRUPT=yes sh install.sh; then exit 1; fi
test "$(readlink "$bin/agent-session")" = "$old/agent-session"
rm "$bin/agent-workspace"
ln -s "$HOME/.profile" "$bin/agent-workspace"
if sh install.sh; then exit 1; fi
test "$(readlink "$bin/agent-workspace")" = "$HOME/.profile"
test "$(readlink "$bin/agent-check")" = "$old/agent-check"
rm "$bin/agent-workspace"
ln -s "$old/agent-workspace" "$bin/agent-workspace"
sh <install.sh
test "$(readlink "$share/current")" = "$share/releases/v$VERSION"
for tool; do
	name=${tool##*/}
	test "$(readlink "$bin/$name")" = "$share/current/$name"
	test "$("$bin/$name" --version)" = "$name $VERSION"
	test "$("$old/$name" --version)" = "$name 0.4.0"
done

# A second upgrade must leave the active version usable until a retry succeeds.
rm "$share/current"
ln -s "$old" "$share/current"
mkdir "$share/releases/.install.lock"
if sh install.sh; then exit 1; fi
rmdir "$share/releases/.install.lock"
if CORRUPT=yes sh install.sh; then exit 1; fi
test "$("$bin/agent-session" --version)" = "agent-session 0.4.0"
sh install.sh
test "$("$bin/agent-session" --version)" = "agent-session $VERSION"
if VERSION=0.4.0 sh install.sh 2>"$tmp/error"; then exit 1; fi
grep -F "Refusing to downgrade" "$tmp/error"
test "$(readlink "$share/current")" = "$share/releases/v$VERSION"
test "$(cat "$HOME/.profile")" = keep
