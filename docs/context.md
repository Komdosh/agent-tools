# Inspect a checkout

Run `agent-context --path . --tools git,cargo,jq` before editing a directory. Use either `--path DIR` or its alias `--cwd DIR` once. Omit both to inspect the current directory. Omit `--tools` to skip tool discovery. The command needs a trusted Git executable on an absolute PATH entry outside the inspected repository. It checks executable bits for requested names without launching those tools.

Read `data.kind` first.

- `repository` identifies the nearest checkout. `root` is the canonical worktree root. `worktree` is `primary` or `linked`. Check `head` for `branch`, `detached` or `unborn`. A detached HEAD has no branch. An unborn branch has no revision. Otherwise `revision` is the full Git object ID.
- `workspace` means a direct child directory has a Git marker. The tool does not open child repositories or search deeper. Select one explicitly to inspect it.
- `outside` means no ancestor or direct child checkout was detected. For both non-repository kinds, `root` is the requested directory and `revision` is null.

A dirty checkout can return exit 0. Staged and unstaged counts can both include the same file. A rename counts once. Conflicts have a separate count. Untracked files are counted individually. Git ignores submodules for this inspection. The upstream name and ahead/behind counts, when available, reflect local refs only.

Instruction entries are candidates in discovery order. The tool looks for regular files from outer directories to the requested directory, preferring `AGENTS.override.md` over `AGENTS.md` in the same scope. For linked worktrees it checks the source checkout and its ancestors first. The host decides which rules apply. Review absolute paths, ref names, revision and requested tool names before sharing output. The report excludes changed filenames, remote URLs and instruction contents.

Exit 2 indicates invalid arguments or an unusable input directory. Exit 3 means the answer is incomplete. Check warnings for missing tools or Git inspection failures. Directory discovery stops after 10,000 entries. Each Git call has a 15-second deadline and a 16 MiB output limit.

Git runs with an isolated environment, disabled protocols, optional locks, hooks and filesystem monitor. System and user Git settings are excluded, so global ignores and filters can differ from an interactive session. Local filter definitions, config includes, explicit worktree redirection and Git pointer files without a matching linked-worktree backlink are unsupported. Use a stable checkout and trusted PATH. These checks do not sandbox Git or protect against concurrent metadata replacement.
