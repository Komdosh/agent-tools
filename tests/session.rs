use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

fn call(dir: &Path, args: &[&str], input: &str, code: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-session"))
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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
    String::from_utf8(out.stdout).unwrap()
}

fn assign(dir: &Path) -> Value {
    let response = call(dir, &["start-final", "qa", "bundle-1", "local"], "", 0);
    let attempt = response.split_once("attempt FINAL ").unwrap().1.trim();
    assert_eq!(attempt.len(), 32);
    assert!(attempt.bytes().all(|c| b"0123456789abcdef".contains(&c)));
    let view = call(dir, &["show"], "", 0);
    for field in [attempt, "qa", "bundle-1", "local"] {
        assert!(view.contains(field), "{view}");
    }
    json!({"verdict":"PASS","scope":"whole-task","tester":"qa","candidate":"bundle-1",
        "stage":"local","attempt":attempt,"evidence":"Opened the tested package."})
}

#[test]
fn markdown_transaction_and_resume() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    call(dir, &["init"], "", 0);
    let response = call(
        dir,
        &["batch"],
        "add A 'release | alpha' #123 1\nstart A editor\n",
        0,
    );
    let token = response.split_once("attempt A ").unwrap().1.trim();
    let plan = dir.join("tasks/execution.plan");
    let view = plan.with_extension("md");
    let baseline = fs::read(&plan).unwrap();
    call(dir, &["batch"], "add B b b 2\nstart C nobody", 2);
    call(dir, &["verify", "A", token, " - "], "", 2);
    assert_eq!(baseline, fs::read(&plan).unwrap());
    call(dir, &["verify", "A", token, "report"], "", 0);
    call(dir, &["check"], "", 3);
    call(dir, &["finish", "PASS", "review"], "", 2);
    fs::write(dir.join("review"), assign(dir).to_string()).unwrap();
    call(dir, &["finish", "PASS", "review"], "", 0);
    call(dir, &["batch"], "priority A P0", 0);
    fs::remove_file(&view).unwrap();
    let text = call(dir, &["show"], "", 0);
    assert_eq!(text, fs::read_to_string(&view).unwrap());
    assert!(text.contains("| A | P0 |") && text.contains("PASS review"));
    assert!(text.contains("release &#124; alpha | #123") && text.contains("| editor | report |"));
    call(dir, &["check"], "", 0);
    call(dir, &["batch"], "reopen A changed\npriority A P2", 0);
    call(dir, &["check"], "", 3);
    assert!(!fs::read_to_string(&view).unwrap().contains("PASS review"));
    fs::write(&view, "manual edit").unwrap();
    call(dir, &["reopen", "A", "retry"], "", 2);
    assert_eq!(fs::read_to_string(&view).unwrap(), "manual edit");
}

#[test]
fn protect_existing_work_and_pins() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    call(dir, &["init"], "", 2);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(dir.join("tasks")).unwrap();
    let view = dir.join("tasks/execution.md");
    fs::write(&view, "legacy").unwrap();
    call(dir, &["init"], "", 2);
    assert_eq!(fs::read_to_string(&view).unwrap(), "legacy");
    fs::remove_file(view).unwrap();
    call(dir, &["init"], "", 0);
    let pin = dir.join("native/agent-plan");
    fs::remove_file(&pin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_agent-plan"), pin).unwrap();
    call(dir, &["add", "A", "a", "a", "1"], "", 2);
    assert!(!dir.join("tasks/execution.plan").exists());
}

#[test]
fn upgrade_accepts_only_an_intact_pair_from_one_installed_release() {
    let root = tempfile::tempdir().unwrap();
    let task = root.path().join("task");
    fs::create_dir(&task).unwrap();
    fs::set_permissions(&task, fs::Permissions::from_mode(0o700)).unwrap();
    call(&task, &["init"], "", 0);
    call(&task, &["add", "A", "build", "check", "1"], "", 0);
    let releases = root.path().join("releases");
    fs::create_dir(&releases).unwrap();
    fs::set_permissions(&releases, fs::Permissions::from_mode(0o700)).unwrap();
    let old = releases.join("v0.4.0");
    let new = releases.join(concat!("v", env!("CARGO_PKG_VERSION")));
    for dir in [&old, &new] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_agent-session"),
            dir.join("agent-session"),
        )
        .unwrap();
    }
    for name in ["agent-lock", "agent-plan"] {
        fs::copy(task.join("native").join(name), old.join(name)).unwrap();
        fs::write(new.join(name), "different release").unwrap();
    }
    let show = || {
        Command::new(new.join("agent-session"))
            .arg(&task)
            .arg("show")
            .output()
            .unwrap()
    };
    let result = show();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stdout,
        fs::read(task.join("tasks/execution.md")).unwrap()
    );
    fs::remove_file(old.join("agent-plan")).unwrap();
    fs::copy(task.join("native/agent-plan"), new.join("agent-plan")).unwrap();
    assert_eq!(show().status.code(), Some(2));
}

#[test]
fn help_and_failed_batch_are_read_only() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for args in [&["--help"][..], &["add", "--help"]] {
        let help = call(dir, args, "", 0);
        assert!(help.contains("add ID") && help.contains("QA REV"));
    }
    assert!(dir.read_dir().unwrap().next().is_none());
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    call(dir, &["init"], "", 0);
    for (line, reason) in [
        ("add C Ship Approved 1 QA,REV", "QA,REV"),
        ("add C Ship Approved 1 QA Missing", "Missing"),
        ("add C Ship Approved 1 QA QA", "Duplicate dependency"),
        ("add C 'Bad quoting", "Malformed shell quoting"),
    ] {
        let error = call(dir, &["batch"], &format!("add QA Test Pass 1\n\n{line}"), 2);
        assert!(
            error.contains("line 3") && error.contains(reason),
            "{error}"
        );
        if line.contains(',') {
            assert!(error.contains("QA REV"));
        }
        assert!(!dir.join("tasks/execution.plan").exists());
    }
    call(
        dir,
        &["batch"],
        "add QA Test Pass 1\nadd REV Review OK 1\nadd C Ship Approved 1 QA REV",
        0,
    );
}

fn verified_task() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    call(dir, &["init"], "", 0);
    let response = call(dir, &["batch"], "add Q Test Pass 1\nstart Q tester", 0);
    let token = response.split_once("attempt Q ").unwrap().1.trim();
    call(dir, &["start-final", "qa", "bundle-1", "local"], "", 2);
    call(dir, &["verify", "Q", token, "acceptance.md"], "", 0);
    root
}

#[test]
fn final_evidence_is_relative_to_task_even_when_launched_elsewhere() {
    let root = verified_task();
    let dir = root.path();
    let report = dir.join("acceptance.md");
    let pending = call(dir, &["check"], "", 3);
    assert!(pending.starts_with("99%") && pending.contains("start-final TESTER CANDIDATE STAGE"));
    let verdict = assign(dir).to_string();
    fs::write(&report, &verdict).unwrap();
    let state = dir.join("tasks/execution.plan");
    let view = state.with_extension("md");
    let before = (fs::read(&state).unwrap(), fs::read(&view).unwrap());
    call(dir, &["finish", "PASS", report.to_str().unwrap()], "", 2);
    let direct = Command::new(env!("CARGO_BIN_EXE_agent-plan"))
        .current_dir(dir.join("tasks"))
        .args(["--markdown", "execution.plan", "finish", "PASS"])
        .arg(&report)
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(2), "{direct:?}");
    call(
        dir,
        &["batch"],
        "priority Q P0\nfinish PASS ./acceptance.md",
        2,
    );
    assert_eq!(
        before,
        (fs::read(&state).unwrap(), fs::read(&view).unwrap())
    );
    let pending = call(dir, &["check"], "", 3);
    assert!(pending.starts_with("99%") && pending.contains("finish PASS FILE"));
    fs::write(dir.join("final.md"), verdict).unwrap();
    call(dir, &["finish", "PASS", "final.md"], "", 0);
    call(dir, &["check"], "", 0);
    fs::remove_file(dir.join("final.md")).unwrap();
    fs::hard_link(&report, dir.join("final.md")).unwrap();
    let alias = call(dir, &["check"], "", 3);
    assert!(alias.contains("item Q") && alias.contains("start-final"));
    let separate = "2026-12-27T18:30Z.json";
    fs::write(dir.join(separate), assign(dir).to_string()).unwrap();
    call(dir, &["finish", "PASS", separate], "", 0);
    assert_eq!(call(dir, &["check"], "", 0), "100% · 1/1 verified\n");
}

#[test]
fn whole_task_pass_requires_the_current_assignment() {
    let root = verified_task();
    let dir = root.path();
    for tester in [
        " Root ",
        "MAIN",
        "author",
        "implementer",
        "komdosh-implementer",
        "komdosh-backend-implementer",
        "self",
        "-",
        " ",
    ] {
        call(dir, &["start-final", tester, "bundle-1", "local"], "", 2);
    }
    call(dir, &["start-final", "qa", " ", "local"], "", 2);
    call(dir, &["start-final", "qa", "bundle-1", "-"], "", 2);
    let old = assign(dir);
    let verdict = assign(dir);
    assert_ne!(old["attempt"], verdict["attempt"]);
    let path = dir.join("final.json");
    let finish = |code| call(dir, &["finish", "PASS", "final.json"], "", code);
    let state = dir.join("tasks/execution.plan");
    let before = fs::read(&state).unwrap();
    fs::write(&path, old.to_string()).unwrap();
    finish(2);
    for (field, bad) in [
        ("scope", "item"),
        ("verdict", "FAIL"),
        ("tester", "other"),
        ("stage", "release"),
        ("candidate", "bundle-2"),
        ("evidence", "  "),
        ("evidence", "-"),
        ("extra", "ignored"),
    ] {
        let mut invalid = verdict.clone();
        invalid[field] = json!(bad);
        fs::write(&path, invalid.to_string()).unwrap();
        finish(2);
    }
    let valid = verdict.to_string();
    fs::write(&path, valid.replacen('{', r#"{"tester":"qa","#, 1)).unwrap();
    finish(2);
    let sequence = [
        "verdict",
        "scope",
        "tester",
        "attempt",
        "candidate",
        "stage",
        "evidence",
    ]
    .map(|field| &verdict[field]);
    fs::write(&path, serde_json::to_vec(&sequence).unwrap()).unwrap();
    finish(2);
    assert_eq!(before, fs::read(state).unwrap());
    fs::write(&path, &valid).unwrap();
    call(dir, &["batch"], "add B More OK 1\nretire B removed", 0);
    finish(2);
    assert!(!call(dir, &["show"], "", 0).contains(verdict["attempt"].as_str().unwrap()));
}

#[test]
fn only_the_original_local_verdict_counts() {
    let root = verified_task();
    let dir = root.path();
    let verdict = assign(dir).to_string();
    let finish = |file, code| call(dir, &["finish", "PASS", file], "", code);
    let path = dir.join("final.json");
    finish("final.json", 2);
    finish("tasks", 2);
    fs::write(dir.join("ci:run"), &verdict).unwrap();
    finish("ci:run", 2);
    fs::write(&path, [0xff]).unwrap();
    finish("final.json", 2);
    let mut oversized = verdict.as_bytes().to_vec();
    oversized.resize(1_048_577, b' ');
    fs::write(&path, oversized).unwrap();
    finish("final.json", 2);
    fs::write(&path, &verdict).unwrap();
    std::os::unix::fs::symlink(&path, dir.join("link")).unwrap();
    finish("link", 2);
    finish("tasks/../final.json", 2);
    fs::hard_link(&path, dir.join("alias")).unwrap();
    finish("final.json", 2);
    fs::remove_file(dir.join("alias")).unwrap();
    assert!(finish("final.json", 0).starts_with("100%"));
    call(dir, &["check"], "", 0);
    fs::write(&path, format!("{verdict}\n")).unwrap();
    let changed = call(dir, &["check"], "", 3);
    assert!(
        changed.starts_with("99%")
            && changed.contains("Restore")
            && changed.contains("start-final")
    );
    let view = call(dir, &["show"], "", 0);
    assert!(!view.contains("100%") && !view.contains("PASS final.json"));
    finish("final.json", 2);
    fs::remove_file(&path).unwrap();
    assert!(!call(dir, &["show"], "", 0).contains("100%"));
    call(dir, &["check"], "", 3);
    fs::write(&path, assign(dir).to_string()).unwrap();
    finish("final.json", 0);
    assign(dir);
    finish("final.json", 2);
    call(dir, &["check"], "", 3);
}

#[test]
fn legacy_markdown_plans_keep_their_original_finish_contract() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("old.plan");
    let legacy = concat!(
        "agent-markdown-v1 41f0c3461f39eeb9a2fb163900d36579595c084b25849ac29b05b8e513f44752\n",
        r#"{"items":{"Q1":{"result":"Test","check":"OK","weight":1,"priority":1,"after":[],"state":{"verified":"Q1.md"},"assigned":"qa"}},"acceptance":"final.md"}"#,
        "\n"
    );
    fs::write(&file, legacy).unwrap();
    for args in [
        vec!["check"],
        vec!["finish", "PASS", "another.md"],
        vec!["check"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_agent-plan"))
            .current_dir(root.path())
            .args(["--markdown", "old.plan"])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(result.stdout.starts_with(b"100%"));
        assert!(fs::read(&file).unwrap().starts_with(b"agent-markdown-v1 "));
    }
}
