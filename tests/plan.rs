use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};
use tempfile::{TempDir, tempdir};

fn command(dir: &TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-plan"));
    cmd.current_dir(dir)
        .arg("plan")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run(dir: &TempDir, args: &[&str], input: &str, code: i32) -> Value {
    let mut child = command(dir)
        .args(args)
        .arg("--brief")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn stale_attempts_cannot_complete_work() {
    let dir = tempdir().unwrap();
    let call = |args: &[&str], code| run(&dir, args, "", code);
    let initial = run(
        &dir,
        &["batch"],
        r#"[["add","A","Build","compiles","2"],["add","B","Test","passes","1","A"],["start","A","worker"]]"#,
        0,
    );
    let first = initial["attempts"]["A"].as_str().unwrap();
    assert_eq!(call(&["start", "A", "worker"], 0)["attempts"]["A"], first);
    call(&["start", "B", "worker"], 2);
    let next = call(&["start", "A", "other"], 0);
    call(&["verify", "A", first, "old"], 2);
    assert_eq!(
        call(
            &[
                "verify",
                "A",
                next["attempts"]["A"].as_str().unwrap(),
                "build"
            ],
            0
        )["percent"],
        67
    );
    let test = call(&["start", "B", "worker"], 0);
    let b = test["attempts"]["B"].as_str().unwrap();
    call(&["verify", "B", b, "tests"], 0);
    assert_eq!(call(&["check"], 3)["percent"], 99);
    call(&["finish", "PASS", "tests"], 2);
    call(&["finish", "PASS", "acceptance"], 0);
    call(&["priority", "A", "P0"], 0);
    assert_eq!(call(&["check"], 0)["percent"], 100);
    assert_eq!(call(&["show"], 0)["plan"]["acceptance"], "acceptance");
    assert_eq!(
        call(&["reopen", "A", "changed"], 0)["stale"],
        json!(["A", "B"])
    );
    assert_eq!(call(&["check"], 3)["percent"], 0);
    call(&["verify", "B", b, "tests"], 2);
}

#[test]
fn invalid_edits_do_not_replace_files() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("plan");
    run(&dir, &["add", "A", "Build", "runs tests", "1", "A"], "", 2);
    assert!(!file.exists());
    run(&dir, &["add", "A", "Build", "runs tests", "1"], "", 0);
    let original = fs::read(&file).unwrap();
    run(
        &dir,
        &["batch"],
        r#"[["add","B","Test","passes","1","A"],["after","A","B"]]"#,
        2,
    );
    assert_eq!(fs::read(&file).unwrap(), original);
    for contents in [
        String::from("notes"),
        String::from_utf8(original)
            .unwrap()
            .replace("Build", "Changed"),
    ] {
        fs::write(&file, &contents).unwrap();
        run(&dir, &["add", "B", "Test", "passes", "1"], "", 2);
        assert_eq!(fs::read_to_string(&file).unwrap(), contents);
    }
}

#[test]
fn concurrent_adds_survive_and_priority_orders_ready_items() {
    let dir = tempdir().unwrap();
    let writers: Vec<_> = (0..8)
        .map(|id| {
            command(&dir)
                .args(["add", &id.to_string(), "Result", "Check", "1"])
                .spawn()
                .unwrap()
        })
        .collect();
    for writer in writers {
        assert!(writer.wait_with_output().unwrap().status.success());
    }
    let result = run(
        &dir,
        &["batch"],
        r#"[["priority","7","P0"],["block","2","missing"],["retire","4","duplicate"]]"#,
        0,
    );
    assert_eq!(result["total"], 7);
    assert_eq!(result["ready"], json!(["7", "0", "1", "3", "5", "6"]));
    let state = run(&dir, &["show"], "", 0);
    assert_eq!(state["plan"]["items"]["4"]["state"]["retired"], "duplicate");
}

#[test]
fn acceptance_rejects_file_aliases_but_keeps_opaque_references() {
    let dir = tempdir().unwrap();
    let call = |args: &[&str], code| run(&dir, args, "", code);
    let report = dir.path().join("proof");
    let start = run(
        &dir,
        &["batch"],
        r#"[["add","Q","Test","OK","1"],["start","Q","tester"]]"#,
        0,
    );
    call(
        &[
            "verify",
            "Q",
            start["attempts"]["Q"].as_str().unwrap(),
            report.to_str().unwrap(),
        ],
        0,
    );
    for alias in ["proof", " ./proof ", "missing/../proof"] {
        call(&["finish", "PASS", alias], 2);
    }
    fs::write(&report, "item").unwrap();
    fs::hard_link(&report, dir.path().join("hard")).unwrap();
    std::os::unix::fs::symlink(&report, dir.path().join("link")).unwrap();
    for alias in ["hard", "link"] {
        call(&["finish", "PASS", alias], 2);
    }
    call(&["finish", "PASS", "other"], 0);
    fs::hard_link(&report, dir.path().join("other")).unwrap();
    assert_eq!(call(&["check"], 3)["percent"], 99);
    assert_eq!(call(&["priority", "Q", "P5"], 0)["percent"], 99);
    assert_eq!(call(&["priority", "Q", "P0"], 0)["percent"], 99);
    call(&["reopen", "Q", "retry"], 0);
    let next = call(&["start", "Q", "tester"], 0);
    call(
        &[
            "verify",
            "Q",
            next["attempts"]["Q"].as_str().unwrap(),
            "ci:run//42",
        ],
        0,
    );
    call(&["finish", "PASS", "ci:run//42"], 2);
    call(&["finish", "PASS", "ci:run/42"], 0);
    call(&["check"], 0);
}
