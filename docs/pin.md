# agent-pin

Freeze the adjacent `agent-lock` and `agent-plan` executables for a task before upgrading.
Use a trusted, stable release directory and an absent target under a trusted parent.
Both tools must be regular executable files without setuid, setgid or shared write permissions.
Do not change the installation during the copy.

```sh
task=$(mktemp -d)
agent-pin "$task/bin"
agent-pin "$task/bin"
"$task/bin/agent-lock" --version
"$task/bin/agent-plan" --version
```

The command stages separate copies, then renames their private directory into place.
It emits JSON with `status` of `pass` and the SHA-256 of each file on success (exit 0).
Repeating the command verifies an existing pair against the installed files.
A partial pair, symlink, hard-linked copy, permission error or content mismatch
returns `invalid` (exit 2) and leaves the existing target intact.
Use a new path for another release. Keep invoking the pinned paths for ongoing work.
Only the two executables are copied. Their data stores remain separate.
