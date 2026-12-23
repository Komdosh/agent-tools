use serde_json::Value;
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};
use tempfile::TempDir;

fn fixture() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for (name, content) in [
        ("active", "mine\nb\nc\nd\n"),
        ("base", "a\nb\nc\nd\n"),
        ("new", "a\nb\nc\nnew\n"),
    ] {
        let dir = root.path().join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), content).unwrap();
    }
    root
}

fn run(root: &Path, action: &str, code: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-skills"));
    cmd.current_dir(root)
        .args(action.split_whitespace())
        .args(["--active", "active"]);
    if action.starts_with("update") || action == "status" {
        cmd.args(["--base", "base"]);
    }
    if action != "status" {
        cmd.args(["--backup", "backup"]);
    }
    if action.starts_with("update") {
        cmd.args(["--upstream", "new"]);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn preview_merge_and_restore() {
    let tmp = fixture();
    let root = tmp.path();
    fs::write(root.join("new/file"), "extra").unwrap();
    fs::write(root.join("active/custom"), "local").unwrap();
    assert_eq!(run(root, "status", 1)["data"]["modified"], true);
    assert_eq!(run(root, "update --check --brief", 0)["would_change"], true);
    assert!(!root.join("backup").exists());
    run(root, "update", 0);
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    assert_eq!(read("active/SKILL.md"), "mine\nb\nc\nnew\n");
    assert_eq!(read("active/file"), "extra");
    assert_eq!(read("active/custom"), "local");
    fs::write(root.join("active/custom"), "later").unwrap();
    run(root, "recover", 2);
    run(root, "restore", 0);
    assert_eq!(read("active/SKILL.md"), "mine\nb\nc\nd\n");
    assert_eq!(read("backup/displaced/custom"), "later");
    assert_eq!(read("active/custom"), "local");
}

#[test]
fn refuse_conflicts_deletions_and_links() {
    let tmp = fixture();
    let root = tmp.path();
    fs::write(root.join("new/SKILL.md"), "theirs\nb\nc\nd\n").unwrap();
    assert_eq!(run(root, "update", 1)["data"]["conflict"], "SKILL.md");
    fs::copy(root.join("base/SKILL.md"), root.join("new/SKILL.md")).unwrap();
    fs::write(root.join("active/file"), "custom").unwrap();
    fs::write(root.join("base/file"), "old").unwrap();
    assert_eq!(run(root, "update", 1)["data"]["conflict"], "file");
    symlink("../active/file", root.join("new/file")).unwrap();
    run(root, "update", 2);
    assert_eq!(
        fs::read_to_string(root.join("active/file")).unwrap(),
        "custom"
    );
    assert!(!root.join("backup").exists());
}

#[test]
fn recover_missing_active_only_from_intact_snapshot() {
    let tmp = fixture();
    let root = tmp.path();
    run(root, "update", 0);
    fs::rename(root.join("active"), root.join("backup/stage")).unwrap();
    let file = root.join("backup/before/SKILL.md");
    let old = fs::read(&file).unwrap();
    fs::write(&file, "damaged").unwrap();
    run(root, "recover", 2);
    assert!(!root.join("active").exists());
    fs::write(file, &old).unwrap();
    run(root, "recover", 0);
    assert_eq!(fs::read(root.join("active/SKILL.md")).unwrap(), old);
}

#[test]
fn unchanged_tree_needs_no_backup() {
    let tmp = fixture();
    let root = tmp.path();
    for dir in ["active", "new"] {
        fs::copy(root.join("base/SKILL.md"), root.join(dir).join("SKILL.md")).unwrap();
    }
    assert_eq!(run(root, "status", 0)["data"]["modified"], false);
    assert_eq!(run(root, "update", 0)["data"]["changed"], false);
    assert!(!root.join("backup").exists());
}

#[test]
fn reject_aliased_inputs_and_nested_backups() {
    let tmp = fixture();
    let root = tmp.path();
    symlink("active", root.join("alias")).unwrap();
    let mut cases = vec![
        ("alias", "base", "backup"),
        ("active", "base", "alias/backup"),
    ];
    if root.join("ACTIVE").exists() {
        cases.extend([
            ("ACTIVE", "active", "backup"),
            ("ACTIVE", "base", "active/backup"),
        ]);
    }
    for (active, base, backup) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-skills"))
            .current_dir(root)
            .args([
                "update",
                "--check",
                "--active",
                active,
                "--base",
                base,
                "--upstream",
                "new",
                "--backup",
                backup,
            ])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "{active} {base} {backup} {out:?}"
        );
    }
}
