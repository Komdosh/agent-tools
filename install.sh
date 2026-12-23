#!/bin/sh
# Install or update the latest stable release in a trusted, user-owned prefix.
set -eu

fail() {
	echo "agent-tools: $*" >&2
	exit 1
}

# Replace a symlink itself, including when its target is a directory.
switch_link() {
	ln -s "$1" "$tmp/next"
	case "$os" in
	apple-darwin) mv -fh "$tmp/next" "$2" ;;
	*) mv -fT "$tmp/next" "$2" ;;
	esac
}

valid_tag() {
	case "$1" in
	*[!v0-9.]*) return 1 ;;
	esac
	printf '%s\n' "$1" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'
}

accept_release() {
	version=${1#"$releases/"}
	if [ "$1" != "$releases/$version" ] || [ ! -d "$1" ] || [ -L "$1" ]; then
		fail "Unrecognized installation at $1"
	fi
	valid_tag "$version" || fail "Unrecognized installation at $1"
	[ -z "$active" ] || [ "$active" = "$1" ] || fail "Conflicting installed versions"
	active=$1
}

install_tools() {
	umask 077
	prefix=${AGENT_TOOLS_PREFIX:-"$HOME/.local"}
	case "$prefix" in
	/*) ;;
	*) fail "AGENT_TOOLS_PREFIX must be an absolute path" ;;
	esac
	bin=$prefix/bin
	share=$prefix/share/agent-tools
	releases=$share/releases
	current=$share/current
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

	mkdir -p "$releases" "$bin"
	lock=$releases/.install.lock
	mkdir "$lock" || fail "Another installer may be running. Check $lock"
	trap 'rmdir "$lock"' EXIT
	trap 'exit 1' HUP INT TERM
	tmp=$(mktemp -d "$share/.install.XXXXXXXX")
	trap 'rm -rf "$tmp"; rmdir "$lock"' EXIT
	cd "$tmp"

	active=
	if [ -L "$current" ]; then
		accept_release "$(readlink "$current")"
	elif [ -e "$current" ]; then
		fail "Keeping $current unchanged"
	fi
	tools="agent-check agent-context agent-doctor agent-evidence agent-lock agent-pin agent-plan agent-session agent-skills agent-test-results agent-workspace"
	for tool in $tools; do
		link=$bin/$tool
		if [ -L "$link" ]; then
			target=$(readlink "$link")
			[ "$target" != "$current/$tool" ] || continue
			case "$target" in
			"$releases"/*/"$tool") accept_release "${target%/*}" ;;
			*) fail "Keeping $link unchanged. Choose another AGENT_TOOLS_PREFIX." ;;
			esac
		elif [ -e "$link" ]; then
			fail "Keeping $link unchanged. Choose another AGENT_TOOLS_PREFIX."
		fi
	done
	if [ -n "$active" ]; then
		for tool in $tools; do
			[ -f "$active/$tool" ] && [ -x "$active/$tool" ] && [ ! -L "$active/$tool" ] ||
				fail "Incomplete or customized release at $active"
		done
	fi

	base=https://github.com/Komdosh/agent-tools/releases
	url=$(curl -q -fsS --proto '=https' -o /dev/null -w '%{redirect_url}' "$base/latest")
	tag=${url#"$base/tag/"}
	valid_tag "$tag" || fail "Could not resolve a stable release"
	if [ -n "$active" ] && [ "$(printf '%s\n' "${active##*/}" "$tag" | sort -t. -k1.2,1n -k2,2n -k3,3n | tail -1)" != "$tag" ]; then
		fail "Refusing to downgrade ${active##*/} to $tag"
	fi
	dest=$releases/$tag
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
	# Migrate direct links while they still resolve to the original binaries.
	if [ ! -L "$current" ]; then
		ln -s "${active:-$dest}" "$current"
	fi
	for tool in $tools; do
		link=$bin/$tool
		if [ ! -L "$link" ]; then
			ln -s "$current/$tool" "$link"
		elif [ "$(readlink "$link")" != "$current/$tool" ]; then
			[ "$(readlink "$link")" = "$active/$tool" ] || fail "Changed during install: $link"
			switch_link "$current/$tool" "$link"
		fi
	done
	if [ -n "$active" ] && [ "$active" != "$dest" ]; then
		[ "$(readlink "$current")" = "$active" ] || fail "Changed during install: $current"
		switch_link "$dest" "$current"
	fi
	echo "Installed Agent Tools $tag in $bin"
	case ":$PATH:" in
	*":$bin:"*) ;;
	*) echo "Add $bin to PATH to use the commands by name." ;;
	esac
	echo "From $bin run ./agent-doctor --task search --compact"
}

install_tools
