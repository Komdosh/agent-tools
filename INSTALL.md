# Install Agent Tools

## One-line install

```sh
curl -fsSL https://raw.githubusercontent.com/Komdosh/agent-tools/main/install.sh | sh
```

This runs the [installer on main](https://github.com/Komdosh/agent-tools/blob/main/install.sh) as your current user. It needs curl, tar with gzip support, standard Unix tools and either sha256sum or shasum. It selects the latest stable GitHub release for macOS or glibc Linux on ARM64 or x86-64. It checks the archive against the same release's SHA256SUMS and runs each binary with `--version`. For independent provenance verification, use the manual instructions below instead.

The default prefix is `$HOME/.local`. Binaries and notices stay together under `share/agent-tools/releases/<tag>`. The installer creates links in `bin` and leaves shell startup files alone. If needed, add the directory for your current shell.

```sh
export PATH="$HOME/.local/bin:$PATH"
agent-doctor --task search --compact
```

Repeating the same installation reuses matching binaries. A conflicting command stops installation. To try a newer release alongside existing tools, choose a fresh absolute prefix.

```sh
curl -fsSL https://raw.githubusercontent.com/Komdosh/agent-tools/main/install.sh | AGENT_TOOLS_PREFIX="$HOME/agent-tools-preview" sh
```

To remove an installation, unlink only the commands that point into that release. Keep the versioned directory until all sessions that use it have finished.

## Install a verified archive

Pick the matching Rust host name for your machine. Linux packages use glibc.
Use a fresh directory. Set VERSION and HOST to the version and architecture you want.

```sh
set -e
VERSION=v0.4.1
HOST=aarch64-apple-darwin
repo=Komdosh/agent-tools
name=agent-tools-$HOST
gh release download "$VERSION" -R "$repo" -p "$name.tar.gz" -p SHA256SUMS
gh attestation verify "$name.tar.gz" -R "$repo" --source-ref "refs/tags/$VERSION" --signer-workflow "$repo/.github/workflows/ci.yml"
grep "  $name.tar.gz$" SHA256SUMS | shasum -a 256 -c -
tar -xzf "$name.tar.gz"
cd "$name"
PATH="$PWD:$PATH" ./demo.sh
```

Other hosts are x86_64-apple-darwin, aarch64-unknown-linux-gnu and x86_64-unknown-linux-gnu.
Use GitHub CLI with access to public attestations for verification.
The binaries are not Apple notarized. Respect your device policy.
Run by absolute path or prepend this directory to PATH in one shell after checking for name collisions.
To roll back, close the shell and select your previous verified directory.
For a first installation remove only the extracted directory and downloaded files.
Keep existing installations intact. Corrections ship under new version tags.

Keep the eleven binaries together. Use absolute paths when a command name is already
installed. The demo changes no shell configuration. Use fresh paths for plans,
locks, pinned helpers and backups. Never point a new tool at a running session's
state or replace a skill while another program is updating it.
