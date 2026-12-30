use agent_tools::{args, capture, emit, invalid, read_file};
use serde_json::{Value, json};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const TOOL: &str = "agent-context";
const HELP: &str = "Inspect a local checkout before making changes.
agent-context --path . --tools git,cargo,jq
--cwd DIR is an alias for --path DIR. Specify the directory only once.
Reads Git metadata, working files and ancestor AGENTS filenames. Checks PATH without running requested tools. Requires trusted Git for repositories. No fetch, submodule scan or host precedence resolution. Output includes absolute paths and ref names.";

fn executable(name: &str, root: &Path) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .find_map(|dir| {
            let p = dir.join(name);
            let path = p.canonicalize().ok()?;
            let meta = path.metadata().ok()?;
            (meta.is_file()
                && meta.permissions().mode() & 0o111 != 0
                && (name != "git" || (!path.starts_with(root) && !p.starts_with(root))))
            .then_some(path)
        })
}

fn instructions(path: &Path, source: Option<&Path>) -> Vec<Value> {
    let mut files = vec![];
    let mut seen = std::collections::HashSet::new();
    for (origin, start) in [("source", source), ("path", Some(path))] {
        let Some(start) = start else { continue };
        for dir in start.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if !seen.insert(dir) {
                continue;
            }
            for name in ["AGENTS.override.md", "AGENTS.md"] {
                let file = dir.join(name);
                if file.is_file() && !file.is_symlink() {
                    files.push(json!({
                        "path": file, "scope": dir, "origin": origin,
                        "override": name == "AGENTS.override.md", "precedence": "candidate"
                    }));
                    break;
                }
            }
        }
    }
    files
}

fn checkout(root: &Path, data: &mut Value) -> Option<PathBuf> {
    let marker = root.join(".git");
    let admin = if marker.is_file() {
        // A linked worktree must point back here, even when using relative paths.
        let pointer = String::from_utf8(read_file(&marker)?).ok()?;
        let admin = root
            .join(pointer.trim_end().strip_prefix("gitdir: ")?)
            .canonicalize()
            .ok()?;
        let backlink = String::from_utf8(read_file(&admin.join("gitdir"))?).ok()?;
        if admin.join(backlink.trim_end()).canonicalize().ok()? != marker {
            return None;
        }
        admin
    } else {
        marker
    };
    let git = executable("git", root)?;
    let run = |argv: &[&str]| {
        capture(
            Command::new(&git)
                .current_dir(root)
                .env_clear()
                .env("GIT_DIR", ".git")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_NO_LAZY_FETCH", "1")
                .args([
                    "--no-pager",
                    "--no-optional-locks",
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "core.untrackedCache=false",
                    "-c",
                    "core.splitIndex=false",
                    "-c",
                    "status.showStash=false",
                ])
                .args(argv),
        )
    };
    // Even read-only status can invoke a clean filter on a modified file.
    let config = run(&["config", "--no-includes", "--null", "--name-only", "--list"])?;
    for key in config.split(|b| *b == 0) {
        let key = key.to_ascii_lowercase();
        if key.starts_with(b"filter.")
            || key.starts_with(b"include.")
            || key.starts_with(b"includeif.")
            || key == b"core.worktree"
        {
            return None;
        }
    }
    let output = run(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--ahead-behind",
        "--untracked-files=all",
        "--ignore-submodules=all",
        "--renames",
    ]);
    // Standard worktrees already identify their common directory. Ask Git for unusual layouts.
    let pointer = admin.join("commondir");
    let common = if output.is_some() && !pointer.try_exists().ok()? {
        admin
    } else if output.is_some()
        && read_file(&pointer).as_deref() == Some(b"../..\n")
        && admin.parent()?.ends_with("worktrees")
    {
        admin.parent()?.parent()?.to_owned()
    } else {
        let path = String::from_utf8(run(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ])?)
        .ok()?;
        PathBuf::from(path.strip_suffix('\n')?)
    };
    let linked = common != root.join(".git");
    data["worktree"] = json!(if linked { "linked" } else { "primary" });
    let output = output?;
    let mut records = output.split(|b| *b == 0);
    let (mut staged, mut unstaged, mut untracked, mut conflicted) = (0, 0, 0, 0);
    let mut oid = None;
    let mut branch = None;
    let mut upstream = Value::Null;
    while let Some(line) = records.next() {
        match line.first() {
            Some(b'1' | b'2') => {
                staged += i32::from(*line.get(2)? != b'.');
                unstaged += i32::from(*line.get(3)? != b'.');
                if line[0] == b'2' {
                    records.next()?;
                }
            }
            Some(b'?') => untracked += 1,
            Some(b'u') => conflicted += 1,
            Some(b'#') => {
                let header = std::str::from_utf8(line).ok()?;
                if let Some(v) = header.strip_prefix("# branch.oid ") {
                    oid = Some(v)
                }
                if let Some(v) = header.strip_prefix("# branch.head ") {
                    branch = Some(v)
                }
                if let Some(v) = header.strip_prefix("# branch.upstream ") {
                    upstream = json!({"name":v})
                }
                if let Some(v) = header.strip_prefix("# branch.ab ") {
                    let (a, b) = v.strip_prefix('+')?.split_once(" -")?;
                    upstream["ahead"] = json!(a.parse::<u64>().ok()?);
                    upstream["behind"] = json!(b.parse::<u64>().ok()?);
                }
            }
            None => (),
            _ => return None,
        }
    }
    let (oid, branch) = (oid?, branch?);
    let unborn = oid == "(initial)";
    let detached = branch == "(detached)";
    data["head"] = json!(if unborn {
        "unborn"
    } else if detached {
        "detached"
    } else {
        "branch"
    });
    data["branch"] = json!((!detached).then_some(branch));
    data["revision"] = json!((!unborn).then_some(oid));
    data["staged"] = json!(staged);
    data["unstaged"] = json!(unstaged);
    data["untracked"] = json!(untracked);
    data["conflicted"] = json!(conflicted);
    data["upstream"] = upstream;
    Some(common)
}

fn main() {
    let mut path = None;
    let mut tools = None;
    for (key, value) in args(TOOL, HELP, &["--path", "--cwd", "--tools"]) {
        match key.as_str() {
            "--path" | "--cwd" if path.is_none() => path = Some(value),
            "--tools" if tools.is_none() => tools = Some(value),
            _ => invalid(TOOL),
        }
    }
    let path = Path::new(path.as_deref().unwrap_or("."))
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir() && p.to_str().is_some())
        .unwrap_or_else(|| invalid(TOOL));
    let mut warnings = vec![];
    let owner = path
        .ancestors()
        .find(|p| p.join(".git").symlink_metadata().is_ok());
    let root = owner.unwrap_or(&path);
    let mut data = json!({"root":root,"tools":{},"revision":null});
    if let Some(names) = tools {
        for name in names.split(',') {
            if name.is_empty()
                || name.starts_with(['.', '-'])
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            {
                invalid(TOOL)
            }
            let found = executable(name, root).is_some();
            if !found {
                warnings.push(format!("Unavailable tool: {name}"))
            }
            data["tools"][name] = json!(found)
        }
    }
    let mut common = None;
    if let Some(dir) = owner {
        data["kind"] = json!("repository");
        if !dir.join(".git").is_symlink() {
            common = checkout(dir, &mut data);
        }
        if common.is_none() {
            warnings.push("Git inspection unavailable. Check Git, local filters, includes and worktree configuration.".into());
        }
    } else {
        let mut workspace = false;
        if let Ok(entries) = fs::read_dir(&path) {
            for entry in entries.take(10001).enumerate() {
                let (i, Ok(e)) = entry else {
                    warnings.push("Cannot inspect directory.".into());
                    break;
                };
                if i == 10000 {
                    warnings.push("Directory scan limit reached.".into());
                    break;
                }
                if e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(".git").exists() {
                    workspace = true;
                    break;
                }
            }
        } else {
            warnings.push("Cannot inspect directory.".into())
        }
        data["kind"] = json!(if workspace { "workspace" } else { "outside" });
    }
    let source = common
        .as_deref()
        .filter(|p| p.ends_with(".git") && *p != root.join(".git"))
        .and_then(Path::parent);
    data["instructions"] = json!(instructions(&path, source));
    if agent_tools::brief() {
        data.as_object_mut().unwrap().retain(|k, v| {
            !(v.is_null() && k != "revision"
                || v.as_array().is_some_and(Vec::is_empty)
                || v.as_object().is_some_and(serde_json::Map::is_empty))
        });
    }
    emit(
        TOOL,
        if warnings.is_empty() { 0 } else { 3 },
        data,
        warnings,
        json!([{"path":path}]),
    )
}
