use serde_json::Value;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn lock(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-lock"));
    cmd.arg("--store").arg(dir.join("locks"));
    cmd
}

fn check(cmd: &mut Command, code: i32) -> Value {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{cmd:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn all_or_nothing_and_child_exit() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let run = |args: &[&str], code| check(lock(dir).args(args), code);
    run(&["--owner", "one", "claim", "a", "b"], 0);
    run(&["--owner", "two", "claim", "c", "b"], 1);
    run(&["--owner", "one", "release", "a", "c"], 2);
    run(&["--owner", "two", "release", "a"], 2);
    assert_eq!(
        run(&["status"], 0)["held"][0]["keys"],
        serde_json::json!(["a", "b"])
    );
    let out = lock(dir)
        .args([
            "--owner",
            "two",
            "run",
            "c",
            "--",
            "sh",
            "-c",
            "echo hi; exit 17",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(17));
    assert_eq!(out.stdout, b"hi\n");
    run(&["--owner", "two", "run", "c", "--", "./missing-xyz"], 2);
    run(&["--owner", "two", "claim", "c"], 0);
    run(&["--owner", "one", "release", "a", "b"], 0);
    fs::write(dir.join("locks/registry.json"), "{").unwrap();
    run(&["--owner", "one", "claim", "a"], 2);
}

#[test]
fn overlapping_waiters_get_priority() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let run = |args: &[&str], code| check(lock(dir).args(args), code);
    run(&["--owner", "one", "claim", "a"], 0);
    let mut first = lock(dir)
        .args(["--owner", "two", "claim", "--wait", "10", "b", "a"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while run(&["queue"], 0)["queue"][0]["owner"] != "two" {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    run(&["--owner", "three", "claim", "b"], 1);
    run(&["--owner", "three", "claim", "--wait", "2", "c"], 0);
    run(&["--owner", "one", "release", "a"], 0);
    assert!(first.wait().unwrap().success());
    let marker = dir.join("late");
    check(
        lock(dir)
            .args(["--owner", "four", "run", "a", "--wait", "1", "--", "touch"])
            .arg(&marker),
        1,
    );
    assert!(!marker.exists());
    assert_eq!(run(&["queue"], 0)["queue"], serde_json::json!([]));
}

#[test]
fn pin_verifies_and_never_replaces() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let target = dir.join("snapshot");
    for name in ["agent-lock", "agent-plan"] {
        let path = dir.join(name);
        fs::write(&path, name).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bin = dir.join("agent-pin");
    fs::copy(env!("CARGO_BIN_EXE_agent-pin"), &bin).unwrap();
    let pin = |code| check(Command::new(&bin).arg(&target), code);
    assert_eq!(pin(0), pin(0));
    fs::write(dir.join("agent-plan"), "changed").unwrap();
    pin(2);
    assert_eq!(
        fs::read_to_string(target.join("agent-plan")).unwrap(),
        "agent-plan"
    );
    fs::remove_file(target.join("agent-plan")).unwrap();
    symlink(dir.join("agent-plan"), target.join("agent-plan")).unwrap();
    pin(2);
}

#[test]
fn interrupted_supervisor_leaves_claim() {
    use std::io::{BufRead, BufReader};
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let mut process = lock(dir)
        .args([
            "--owner",
            "one",
            "run",
            "key",
            "--",
            "sh",
            "-c",
            "echo ready; read line",
        ])
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let input = process.stdin.take().unwrap();
    let mut message = String::new();
    BufReader::new(process.stdout.take().unwrap())
        .read_line(&mut message)
        .unwrap();
    assert_eq!(message.trim(), "ready");
    check(lock(dir).args(["--owner", "one", "release", "key"]), 2);
    process.kill().unwrap();
    process.wait().unwrap();
    check(lock(dir).args(["--owner", "two", "claim", "key"]), 1);
    drop(input);
    check(lock(dir).args(["--owner", "one", "release", "key"]), 0);
}

#[test]
fn informational_flags_are_standalone_or_child_arguments() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    for flag in ["--version", "--help"] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_agent-lock"))
                .arg(flag)
                .output()
                .unwrap()
                .status
                .success()
        );
        check(
            lock(dir).args(["--owner", "qa", "run", flag, "--", "false"]),
            2,
        );
        check(lock(dir).args(["--owner", "qa", "claim", "build", flag]), 2);
    }
    assert!(!dir.join("locks").exists());
    let out = lock(dir)
        .args([
            "--owner",
            "qa",
            "run",
            "build",
            "--",
            "printf",
            "%s %s",
            "--version",
            "--help",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"--version --help");
}
