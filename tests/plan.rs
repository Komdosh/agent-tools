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
    assert!(
        call(&["check"], 3)["next"]
            .as_str()
            .unwrap()
            .contains("verify A")
    );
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
    let pending = call(&["check"], 3);
    assert_eq!(pending["percent"], 99);
    assert!(pending["next"].as_str().unwrap().contains("finish PASS"));
    call(&["finish", "PASS", "tests"], 2);
    call(&["finish", "PASS", "acceptance"], 0);
    call(&["priority", "A", "P0"], 0);
    let done = call(&["check"], 0);
    assert_eq!(done["percent"], 100);
    assert!(done.get("next").is_none());
    assert_eq!(call(&["show"], 0)["plan"]["acceptance"], "acceptance");
    assert_eq!(
        call(&["reopen", "A", "changed"], 0)["stale"],
        json!(["A", "B"])
    );
    let reopened = call(&["check"], 3);
    assert_eq!(reopened["percent"], 0);
    assert!(reopened["next"].as_str().unwrap().contains("start A"));
    call(&["verify", "B", b, "tests"], 2);
    call(&["block", "A", "missing input"], 0);
    assert!(
        call(&["check"], 3)["next"]
            .as_str()
            .unwrap()
            .contains("blocked")
    );
    call(&["retire", "B", "cancelled"], 0);
    call(&["retire", "A", "cancelled"], 0);
    assert!(
        call(&["check"], 3)["next"]
            .as_str()
            .unwrap()
            .contains("add ID")
    );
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
fn timestamped_report_is_a_path() {
    let dir = tempdir().unwrap();
    let report = "2026-12-27T18:30Z.xml";
    fs::write(dir.path().join(report), "item").unwrap();
    let start = run(
        &dir,
        &["batch"],
        r#"[["add","A","Test","OK","1"],["start","A","tester"]]"#,
        0,
    );
    let token = start["attempts"]["A"].as_str().unwrap();
    run(&dir, &["verify", "A", token, report], "", 0);
    let before = fs::read(dir.path().join("plan")).unwrap();
    run(&dir, &["finish", "PASS", &format!("./{report}")], "", 2);
    assert_eq!(before, fs::read(dir.path().join("plan")).unwrap());
    let check = command(&dir).arg("check").output().unwrap();
    assert_eq!(check.status.code(), Some(3));
    let full: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(full["data"]["percent"], 99);
    assert!(
        full["data"]["next"]
            .as_str()
            .unwrap()
            .contains("finish PASS")
    );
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
    let alias = call(&["check"], 3);
    assert_eq!(alias["percent"], 99);
    let next = alias["next"].as_str().unwrap();
    assert!(next.contains("item Q") && next.contains("finish PASS"));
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
