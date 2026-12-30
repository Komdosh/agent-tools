use serde_json::{Value, json};
use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn git(dir: &Path, argv: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Example",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(argv)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{argv:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn init(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
}

fn commit(dir: &Path, text: &str) {
    fs::write(dir.join("file"), text).unwrap();
    git(dir, &["add", "file"]);
    git(dir, &["commit", "-m", "example"]);
}

fn inspect(dir: &Path, tools: &str, code: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-context"));
    cmd.arg("--path")
        .arg(dir)
        .env(
            "PATH",
            format!("{}:{}", dir.display(), env::var("PATH").unwrap()),
        )
        .env("GIT_DIR", "IGNORE_THIS")
        .args(["--tools", tools]);
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE_MARKER"))
    }
    let mut result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let short = cmd.arg("--brief").output().unwrap();
    assert_eq!(out.status, short.status);
    assert!(short.stderr.is_empty());
    let brief: Value = serde_json::from_slice(&short.stdout).unwrap();
    assert_eq!(brief["status"], result["status"]);
    assert_eq!(
        brief
            .get("warnings")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
        result["warnings"]
    );
    for (key, value) in result["data"].as_object().unwrap() {
        if *value != serde_json::json!([]) && *value != serde_json::json!({}) {
            assert_eq!(brief[key], *value);
        }
    }
    result["data"].take()
}

#[test]
fn cwd_is_a_strict_alias_for_path() {
    let tmp = tempfile::tempdir().unwrap();
    init(&tmp.path().join("repo"));
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_agent-context"))
            .current_dir(tmp.path())
            .args(args)
            .output()
            .unwrap()
    };
    let full = run(&["--path", "repo"]);
    assert!(full.status.success());
    assert_eq!(run(&["--cwd", "repo"]), full);
    let missing = "missing-tool-example-123";
    let brief = run(&["--path", "repo", "--tools", missing, "--brief"]);
    assert_eq!(brief.status.code(), Some(3));
    assert_eq!(
        run(&["--brief", "--tools", missing, "--cwd", "repo"]),
        brief
    );

    for args in [
        &["--cwd"][..],
        &["--cwd", "--brief"],
        &["--cwd", ""],
        &["--cwd", "absent"],
        &["--cwd", "repo", "--cwd", "."],
        &["--path", "repo", "--path", "."],
        &["--path", "repo", "--cwd", "."],
        &["--cwd", "repo", "--path", "."],
    ] {
        assert_eq!(run(args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn discovery_and_missing_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    assert_eq!(inspect(&dir, "git", 0)["kind"], "outside");
    let outer = dir.join("outer");
    let inner = outer.join("inner");
    init(&outer);
    init(&inner);
    init(&dir.join("sibling"));
    assert_eq!(inspect(&dir, "git", 0)["kind"], "workspace");
    fs::create_dir(inner.join("sub")).unwrap();
    let d = inspect(&inner.join("sub"), "git,missing-tool-example-123", 3);
    assert_eq!(d["root"], json!(inner));
    assert_eq!(d["head"], "unborn");
    assert_eq!(d["branch"], "main");
    assert!(d["revision"].is_null());
    assert_eq!(d["tools"]["missing-tool-example-123"], false);
    inspect(&inner, "../git", 2);
    fs::create_dir(inner.join("sub/.git")).unwrap();
    let broken = inspect(&inner.join("sub"), "git", 3);
    assert!(broken["revision"].is_null());
    assert!(broken.get("worktree").is_none());
}

#[test]
fn detached_linked_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let main = dir.join("source/main");
    let other = dir.join("linked");
    init(&main);
    commit(&main, "start");
    let oid = git(&main, &["rev-parse", "HEAD"]);
    git(
        &main,
        &["worktree", "add", "--detach", other.to_str().unwrap()],
    );
    for f in [
        dir.join("source/AGENTS.md"),
        other.join("AGENTS.md"),
        other.join("AGENTS.override.md"),
    ] {
        fs::write(f, "PRIVATE_MARKER").unwrap();
    }
    git(&other, &["mv", "file", "renamed"]);
    fs::write(other.join("renamed"), "unstaged").unwrap();
    fs::write(other.join("PRIVATE_MARKER\nfile"), "test").unwrap();
    let index = git(&other, &["rev-parse", "--git-path", "index"]);
    let snapshot = || {
        [
            fs::read(&index).unwrap(),
            fs::read(main.join(".git/index")).unwrap(),
            fs::read(main.join("file")).unwrap(),
            fs::read(other.join("renamed")).unwrap(),
        ]
    };
    let before = snapshot();
    let d = inspect(&other, "git", 0);
    assert_eq!(before, snapshot());
    assert_eq!(d["worktree"], "linked");
    assert_eq!(d["root"], json!(other));
    assert_eq!(d["revision"], oid);
    assert_eq!(d["head"], "detached");
    assert!(d["branch"].is_null());
    assert_eq!(d["staged"], 1);
    assert_eq!(d["unstaged"], 1);
    assert_eq!(d["untracked"], 3);
    let files = d["instructions"].as_array().unwrap();
    let tail = &files[files.len() - 2..];
    assert_eq!(tail[0]["path"], json!(dir.join("source/AGENTS.md")));
    assert_eq!(tail[1]["path"], json!(other.join("AGENTS.override.md")));
    assert_eq!(tail[1]["override"], true);

    // Nonstandard commondir contents must still resolve through Git.
    let admin = git(&other, &["rev-parse", "--absolute-git-dir"]);
    fs::write(
        Path::new(&admin).join("commondir"),
        format!("{}/.git\n", main.display()),
    )
    .unwrap();
    assert_eq!(inspect(&other, "git", 0), d);
    fs::write(Path::new(&admin).join("commondir"), "missing\n").unwrap();
    let broken = inspect(&other, "git", 3);
    assert!(broken.get("worktree").is_none());
    assert!(broken["revision"].is_null());
}

#[test]
fn conflict_is_counted_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init(dir);
    commit(dir, "base");
    git(dir, &["checkout", "-b", "topic"]);
    commit(dir, "one");
    git(dir, &["checkout", "main"]);
    commit(dir, "two");
    assert_eq!(
        Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Example",
                "-c",
                "user.email=test@example.invalid",
                "merge",
                "topic"
            ])
            .output()
            .unwrap()
            .status
            .code(),
        Some(1)
    );
    let d = inspect(dir, "git", 0);
    assert_eq!(d["conflicted"], 1);
    assert_eq!(d["staged"], 0);
    assert_eq!(d["unstaged"], 0);
}

#[test]
fn no_repository_commands_or_remote_access() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    init(&dir);
    commit(&dir, "base");
    git(&dir, &["remote", "add", "origin", "ext::PRIVATE_MARKER"]);
    git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&dir, &["branch", "--set-upstream-to=origin/main"]);
    commit(&dir, "next");
    let refs = git(&dir, &["show-ref"]);
    for file in ["git", "helper", ".git/hooks/post-index-change", "AGENTS.md"] {
        let p = dir.join(file);
        fs::write(&p, "#!/bin/sh\ntouch triggered\nexit 1\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(dir.join("file"), "dirty").unwrap();
    git(&dir, &["config", "core.fsmonitor", "./helper"]);
    git(&dir, &["config", "diff.external", "./helper"]);
    let d = inspect(&dir, "helper,git", 0);
    assert_eq!(d["tools"]["helper"], true);
    assert_eq!(d["unstaged"], 1);
    assert_eq!(
        d["upstream"],
        json!({"name":"origin/main","ahead":1,"behind":0})
    );
    fs::write(dir.join(".gitattributes"), "file filter=unsafe\n").unwrap();
    git(&dir, &["config", "filter.unsafe.clean", "./helper"]);
    inspect(&dir, "git", 3);
    assert!(!dir.join("triggered").exists());
    assert_eq!(refs, git(&dir, &["show-ref"]));
}

#[test]
fn rejects_redirected_git_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    init(&dir.join("main"));
    commit(&dir.join("main"), "unrelated");
    fs::create_dir(dir.join("fake")).unwrap();
    fs::write(dir.join("fake/.git"), "gitdir: ../main/.git\n").unwrap();
    assert!(inspect(&dir.join("fake"), "git", 3)["revision"].is_null());
    git(&dir.join("main"), &["config", "include.path", "extra"]);
    inspect(&dir.join("main"), "git", 3);
}
