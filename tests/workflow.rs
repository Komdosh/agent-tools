use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};

#[test]
fn doctor_limits_probes_and_protects_raw_output() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp.path().join("hyperfine");
    fs::write(&exe, "#!/bin/sh\necho 'tool 1.2.3 PRIVATE'\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-doctor"));
    cmd.env("PATH", tmp.path())
        .args(["--compact", "--strict", "--task", "bench"]);
    let out = cmd.output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["tools"].as_object().unwrap().len(), 1);
    assert_eq!(v["tools"]["hyperfine"]["version"], "1.2.3");
    assert!(!v.to_string().contains("PRIVATE"));
    fs::remove_file(exe).unwrap();
    assert_eq!(cmd.output().unwrap().status.code(), Some(1));
    assert_eq!(cmd.arg("--online").output().unwrap().status.code(), Some(2));
}

#[test]
fn discover_nearest_workflows_without_following_links() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().canonicalize().unwrap();
    let skill = p.join(".agents/skills/build");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "PRIVATE").unwrap();
    fs::create_dir_all(p.join("repo/.git")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-workspace"));
    cmd.current_dir(p.join("repo")).args(["--brief", "/build"]);
    assert_eq!(cmd.output().unwrap().status.code(), Some(3));
    let out = cmd.arg("--root").arg(&p).output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["paths"], json!([skill.join("SKILL.md")]));
    assert!(!v.to_string().contains("PRIVATE"));
    symlink(&skill, p.join("repo/.agents")).unwrap();
    assert_eq!(cmd.output().unwrap().status.code(), Some(3));
    assert_eq!(
        cmd.arg("../escape").output().unwrap().status.code(),
        Some(2)
    );
}

#[test]
fn combined_preserves_failures_even_when_waived() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().canonicalize().unwrap();
    let repo = p.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--template="]);
    git(&[
        "-c",
        "user.name=Demo",
        "-c",
        "user.email=demo@example.org",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    let rev = git(&["rev-parse", "HEAD"]);
    let criteria = json!({"schema_version":1,"revision":rev,"run_id":"job","task":"test","target":"local","digest":format!("sha256:{}","d".repeat(64)),"since":"2026-01-01T00:00:00Z","requirements":[{"id":"AC","text":"Tests","checks":["tests"]}]});
    fs::write(repo.join("requirements"), criteria.to_string()).unwrap();
    fs::write(
        repo.join("obs"),
        r#"{"schema_version":1,"observations":[]}"#,
    )
    .unwrap();
    let report = |content: &str| {
        let xml =
            format!(r#"<testsuite><testcase name="example">{content}</testcase></testsuite>"#);
        let digest = format!("{:x}", Sha256::digest(xml.as_bytes()));
        fs::write(repo.join("report.xml"), xml).unwrap();
        fs::write(repo.join("run"),json!({"run_id":"job","task":"test","revision":rev,"reports":[{"path":"report.xml","sha256":digest}]}).to_string()).unwrap();
    };
    let run = |dir: &str, code| {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&repo)
            .arg(p.join(dir))
            .args(["requirements", "obs", "run", "report.xml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code != 0 && dir != "ok" {
            assert!(!p.join(dir).join("handoff.json").exists());
        }
        out
    };
    report("");
    let original = run("ok", 0);
    let occupied = run("ok", 2);
    assert!(String::from_utf8_lossy(&occupied.stderr).contains("output already exists"));
    let verify = |code, reason: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&p)
            .args(["--verify", "ok"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code == 0 {
            assert_eq!(out.stdout, original.stdout);
        } else {
            assert!(out.stdout.is_empty());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(reason),
                "{out:?}"
            );
        }
    };
    let handoff = p.join("ok/handoff.json");
    let saved: Value = serde_json::from_slice(&fs::read(&handoff).unwrap()).unwrap();
    assert_eq!(saved["inputs"]["checkout"], json!(repo));
    assert_eq!(saved["inputs"]["reports"], json!(["report.xml"]));
    assert_eq!(
        fs::metadata(&handoff).unwrap().permissions().mode() & 0o777,
        0o600
    );
    verify(0, "");
    for (name, reason) in [
        ("repo/run", "manifest"),
        ("repo/requirements", "criteria"),
        ("repo/obs", "observations"),
        ("repo/report.xml", "reports"),
        ("ok/evidence.json", "evidence.json"),
        ("ok/tests.exit", "tests.exit"),
        ("ok/context.stderr", "context.stderr"),
    ] {
        let file = p.join(name);
        let bytes = fs::read(&file).unwrap();
        let mut changed = bytes.clone();
        changed.push(b' ');
        fs::write(&file, changed).unwrap();
        verify(2, reason);
        fs::write(&file, bytes).unwrap();
    }
    fs::rename(repo.join("report.xml"), p.join("copy.xml")).unwrap();
    verify(2, "missing report");
    fs::rename(p.join("copy.xml"), repo.join("report.xml")).unwrap();
    verify(0, "");
    git(&[
        "-c",
        "user.name=Demo",
        "-c",
        "user.email=demo@example.org",
        "commit",
        "--allow-empty",
        "-m",
        "new",
    ]);
    verify(2, "revision changed");
    git(&["checkout", "--detach", &rev]);
    run("repo/invalid", 2);
    assert!(!repo.join("invalid").exists());
    assert_eq!(
        fs::metadata(p.join("ok")).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::write(repo.join("report.xml"), "<testsuite/>").unwrap();
    run("empty", 3);
    report("<failure/>");
    let mut waiver = criteria;
    waiver["requirements"][0] =
        json!({"id":"AC","text":"Tests","checks":[],"not_applicable":"example"});
    fs::write(repo.join("requirements"), waiver.to_string()).unwrap();
    run("failed", 1);
    report("");
    waiver["run_id"] = json!("another-job");
    fs::write(repo.join("requirements"), waiver.to_string()).unwrap();
    run("waived", 0);
    let mismatch = Command::new(env!("CARGO_BIN_EXE_agent-check"))
        .current_dir(&p)
        .args(["--verify", "waived"])
        .output()
        .unwrap();
    assert_eq!(mismatch.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("provenance"));
    for (stage, code) in [("context", "0"), ("tests", "1"), ("evidence", "0")] {
        let path = p.join("failed").join(stage);
        assert_eq!(
            fs::read_to_string(path.with_extension("exit"))
                .unwrap()
                .trim(),
            code
        );
        assert!(path.with_extension("json").is_file() && path.with_extension("stderr").is_file());
    }
}

#[test]
fn introspection_cannot_skip_a_check() {
    for (tool, option) in [
        (env!("CARGO_BIN_EXE_agent-doctor"), "--strict"),
        (env!("CARGO_BIN_EXE_agent-workspace"), "build"),
    ] {
        for flag in ["--version", "--help"] {
            for args in [[option, flag], [flag, option]] {
                let out = Command::new(tool).args(args).output().unwrap();
                assert_eq!(out.status.code(), Some(2), "{out:?}");
            }
        }
    }
}

#[test]
fn check_distinguishes_missing_reports_and_wrong_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agent-check"));
    command
        .current_dir(tmp.path())
        .args(["audit", "criteria", "obs", "run"]);
    let missing = command.output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("missing reports"));
    let wrong = command.arg("report.xml").output().unwrap();
    assert_eq!(wrong.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("wrong checkout"));
    assert!(!tmp.path().join("audit").exists());
}
