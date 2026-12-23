#!/bin/sh
# Install the latest stable release without replacing existing commands.
set -eu

fail() {
	echo "agent-tools: $*" >&2
	exit 1
}

install_tools() {
	umask 077
	prefix=${AGENT_TOOLS_PREFIX:-"$HOME/.local"}
	case "$prefix" in
	/*) ;;
	*) fail "AGENT_TOOLS_PREFIX must be an absolute path" ;;
	esac
	bin=$prefix/bin
	releases=$prefix/share/agent-tools/releases
	case "$(uname -s)" in
	Darwin) os=apple-darwin ;;
	Linux) os=unknown-linux-gnu ;;
	*) fail "Expected macOS or Linux with glibc" ;;
	esac
	case "$(uname -m)" in
	arm64 | aarch64) arch=aarch64 ;;
	x86_64 | amd64) arch=x86_64 ;;
	*) fail "Expected ARM64 or x86-64" ;;
	esac
	name=agent-tools-$arch-$os
	if command -v sha256sum >/dev/null 2>&1; then
		hash=sha256sum
	elif command -v shasum >/dev/null 2>&1; then
		hash=shasum
	else
		fail "Install sha256sum or shasum"
	fi

	base=https://github.com/Komdosh/agent-tools/releases
	url=$(curl -q -fsS --proto '=https' -o /dev/null -w '%{redirect_url}' "$base/latest")
	tag=${url#"$base/tag/"}
	echo "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail "Could not resolve a stable release"
	dest=$releases/$tag
	tools="agent-check agent-context agent-doctor agent-evidence agent-lock agent-pin agent-plan agent-session agent-skills agent-test-results agent-workspace"
	for tool in $tools; do
		link=$bin/$tool
		if [ -e "$link" ] || [ -L "$link" ]; then
			[ -L "$link" ] && [ "$(readlink "$link")" = "$dest/$tool" ] ||
				fail "Keeping $link unchanged. Choose another AGENT_TOOLS_PREFIX."
		fi
	done

	mkdir -p "$releases" "$bin"
	tmp=$(mktemp -d "$releases/.install.XXXXXXXX")
	trap 'rm -rf "$tmp"' EXIT
	trap 'exit 1' HUP INT TERM
	cd "$tmp"
	for asset in SHA256SUMS "$name.tar.gz"; do
		curl -q -fsSL --proto '=https' --proto-redir '=https' -o "$asset" "$base/download/$tag/$asset"
	done
	awk -v file="$name.tar.gz" 'NF == 2 && $2 == file { print $1 "  " file; count++ } END { if (count != 1) exit 1 }' SHA256SUMS >check ||
		fail "Expected one checksum for $name.tar.gz"
	if [ "$hash" = sha256sum ]; then
		sha256sum -c check
	else
		shasum -a 256 -c check
	fi
	tar -xzf "$name.tar.gz"
	for tool in $tools; do
		[ -f "$name/$tool" ] && [ ! -L "$name/$tool" ] && [ "$("$name/$tool" --version)" = "$tool ${tag#v}" ] ||
			fail "Cannot run $tool from $tag on this system"
	done
	mkdir "$releases/.$tag.lock" || fail "Installation already in progress for $tag"
	trap 'rmdir "$releases/.$tag.lock"; rm -rf "$tmp"' EXIT
	if [ -e "$dest" ] || [ -L "$dest" ]; then
		[ -d "$dest" ] && [ ! -L "$dest" ] || fail "Unsafe destination $dest"
		for tool in $tools; do
			if [ ! -f "$dest/$tool" ] || [ ! -x "$dest/$tool" ] || [ -L "$dest/$tool" ] || ! cmp -s "$name/$tool" "$dest/$tool"; then
				fail "Existing release differs at $dest/$tool"
			fi
		done
	else
		mv "$name" "$dest"
	fi
	for tool in $tools; do
		[ -L "$bin/$tool" ] || ln -s "$dest/$tool" "$bin/$tool"
	done
	echo "Installed Agent Tools $tag in $bin"
	case ":$PATH:" in
	*":$bin:"*) ;;
	*) echo "Add $bin to PATH to use the commands by name." ;;
	esac
	echo "From $bin run ./agent-doctor --task search --compact"
}

install_tools
