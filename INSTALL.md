# Install Agent Tools

## One-line install or update

```sh
curl -fsSL https://raw.githubusercontent.com/Komdosh/agent-tools/main/install.sh | sh
```

This runs the [installer on main](https://github.com/Komdosh/agent-tools/blob/main/install.sh) as your current user. It needs curl, tar with gzip support, standard Unix tools and either sha256sum or shasum. It selects the latest stable GitHub release for macOS or glibc Linux on ARM64 or x86-64. It checks the archive against the same release's SHA256SUMS and runs each binary with `--version`. For independent provenance verification, use the manual instructions below instead.

The default prefix is `$HOME/.local`. Binaries and notices stay together under `share/agent-tools/releases/<tag>`. The installer creates links in `bin` and leaves shell startup files alone. If needed, add the directory for your current shell.

```sh
export PATH="$HOME/.local/bin:$PATH"
agent-doctor --task search --compact
```

### Updating an existing installation

Run the same command with the same prefix. On the first upgrade, the installer recognizes the original direct links and routes them through `share/agent-tools/current` while they still point to the old binaries. After checking the new release it switches that single link atomically. Reinstalling the same release reuses matching binaries. A failed download or checksum leaves the active version in place.

Only use a trusted prefix you own. The installer leaves settings, skill edits, task files and previous releases alone. It stops on unrelated commands, conflicting links, changed destination binaries or a downgrade. Keep custom wrappers separate. To install alongside a customized setup, choose a fresh absolute prefix.

```sh
curl -fsSL https://raw.githubusercontent.com/Komdosh/agent-tools/main/install.sh | AGENT_TOOLS_PREFIX="$HOME/agent-tools-preview" sh
```

### Sessions and recovery

Keep old release directories intact while tasks use them. For long-running scripts, save the physical version directory once with `tools=$(cd -P "$HOME/.local/share/agent-tools/current" && pwd)` and invoke `"$tools/agent-session"` or other commands directly. For a temporary rollback use the original version directory on PATH in a separate shell. Never repin a running task.

After an interruption, confirm no installer is running before removing an empty `share/agent-tools/releases/.install.lock` with `rmdir`. Rerun the same command. To uninstall, unlink only the managed links in `bin` and the matching `current` link after all dependent tasks have finished.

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
