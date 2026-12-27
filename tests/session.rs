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

#[test]
fn final_evidence_is_relative_to_task_even_when_launched_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    call(dir, &["init"], "", 0);
    let response = call(dir, &["batch"], "add Q Test Pass 1\nstart Q tester", 0);
    let token = response.split_once("attempt Q ").unwrap().1.trim();
    let report = dir.join("acceptance.md");
    fs::write(&report, "item").unwrap();
    call(dir, &["verify", "Q", token, "acceptance.md"], "", 0);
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
    assert!(pending.starts_with("99%") && pending.contains("finish PASS"));
    call(dir, &["finish", "PASS", "final.md"], "", 0);
    fs::hard_link(&report, dir.join("final.md")).unwrap();
    let alias = call(dir, &["check"], "", 3);
    assert!(alias.contains("item Q") && alias.contains("finish PASS"));
    call(dir, &["finish", "PASS", "separate.md"], "", 0);
    assert_eq!(call(dir, &["check"], "", 0), "100% · 1/1 verified\n");
}
