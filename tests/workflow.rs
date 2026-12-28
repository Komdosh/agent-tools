use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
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
fn denials_include_overrides_even_without_a_default_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut expected = Vec::new();
    for name in ["AGENTS.override.md", "AGENTS.md"] {
        fs::write(root.join(name), "private").unwrap();
        expected.push(root.join(name));
        let out = Command::new(env!("CARGO_BIN_EXE_agent-workspace"))
            .current_dir(&root)
            .args(["--brief", "--denials"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["paths"], json!(expected));
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn checkout(p: &Path) -> (PathBuf, Value) {
    let repo = p.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--template="]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Demo",
            "-c",
            "user.email=demo@example.org",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    let rev = git(&repo, &["rev-parse", "HEAD"]);
    let criteria = json!({"schema_version":1,"revision":rev,"run_id":"job","task":"test","target":"local","digest":format!("sha256:{}","d".repeat(64)),"since":"2026-01-01T00:00:00Z","requirements":[{"id":"AC","text":"Tests","checks":["tests"]}]});
    fs::write(repo.join("requirements"), criteria.to_string()).unwrap();
    fs::write(
        repo.join("obs"),
        r#"{"schema_version":1,"observations":[]}"#,
    )
    .unwrap();
    (repo, criteria)
}

#[test]
fn combined_preserves_failures_even_when_waived() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().canonicalize().unwrap();
    let (repo, mut waiver) = checkout(&p);
    let rev = waiver["revision"].as_str().unwrap().to_owned();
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
    assert!(String::from_utf8_lossy(&original.stderr).contains("runner result unbound"));
    let strict = Command::new(env!("CARGO_BIN_EXE_agent-check"))
        .current_dir(&p)
        .args(["--verify", "ok", "--require-runner"])
        .output()
        .unwrap();
    assert_eq!(strict.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&strict.stderr).contains("runner result is required"));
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
            assert!(String::from_utf8_lossy(&out.stderr).contains("runner result unbound"));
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
    assert!(saved["inputs"].get("expected_cases").is_none());
    assert!(saved["inputs"].get("runner_result").is_none());
    assert_eq!(
        fs::metadata(&handoff).unwrap().permissions().mode() & 0o777,
        0o600
    );
    verify(0, "");
    for (name, reason) in [
        ("repo/run", "manifest"),
        ("repo/requirements", "criteria"),
        ("repo/obs", "observations"),
        ("repo/report.xml", "changed report 'report.xml'"),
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
    verify(2, "missing or unreadable report 'report.xml'");
    fs::rename(p.join("copy.xml"), repo.join("report.xml")).unwrap();
    fs::write(repo.join("unrelated"), "private").unwrap();
    verify(2, "checkout untracked changed");
    fs::remove_file(repo.join("unrelated")).unwrap();
    verify(0, "");
    git(
        &repo,
        &[
            "-c",
            "user.name=Demo",
            "-c",
            "user.email=demo@example.org",
            "commit",
            "--allow-empty",
            "-m",
            "new",
        ],
    );
    verify(2, "revision changed");
    git(&repo, &["checkout", "--detach", &rev]);
    run("repo/invalid", 2);
    assert!(!repo.join("invalid").exists());
    assert_eq!(
        fs::metadata(p.join("ok")).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::write(repo.join("report.xml"), "<testsuite/>").unwrap();
    run("empty", 3);
    report("<failure/>");
    waiver["requirements"][0] =
        json!({"id":"AC","text":"Tests","checks":[],"not_applicable":"example"});
    fs::write(repo.join("requirements"), waiver.to_string()).unwrap();
    run("failed", 1);
    report("");
    run("waived", 0);
    waiver["run_id"] = json!("another-job");
    fs::write(repo.join("requirements"), waiver.to_string()).unwrap();
    let mismatch = run("wrong-run", 2);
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
fn handoff_checks_planned_cases_and_the_tested_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (repo, criteria) = checkout(&root);
    let run = |dir: &str, code| {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&repo)
            .args(["--expected-cases", "cases"])
            .arg(root.join(dir))
            .args(["requirements", "obs", "run", "report.xml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(root.join(dir).join("handoff.json").exists(), code == 0);
    };
    let verify = |code, reason: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&root)
            .args(["--verify", "ok"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(message.contains(reason), "{out:?}");
        assert!(!message.contains("PRIVATE") && !message.contains(root.to_str().unwrap()));
        assert!(message.len() <= 256);
    };
    let mut cases = json!({"run_id":"job","task":"test","revision":criteria["revision"],
        "cases":[["","","a"],["","","b"]]});
    fs::write(repo.join("cases"), cases.to_string()).unwrap();
    let xml = "<testsuite><testcase name='a'/></testsuite>";
    let shard = |path: &str, text: &str| json!({"path":path,"sha256":format!("{:x}", Sha256::digest(text))});
    let mut manifest = json!({"run_id":"job","task":"test","revision":criteria["revision"],
        "reports":[shard("report.xml",xml)]});
    fs::write(repo.join("report.xml"), xml).unwrap();
    fs::write(repo.join("run"), manifest.to_string()).unwrap();
    run("missing", 3);
    let tests: Value =
        serde_json::from_slice(&fs::read(root.join("missing/tests.json")).unwrap()).unwrap();
    assert_eq!(tests["data"]["coverage"]["missing"], json!([1]));
    cases["cases"] = json!([["", "", "a"]]);
    fs::write(repo.join("cases"), cases.to_string()).unwrap();
    fs::write(repo.join("app"), "old").unwrap();
    manifest["inputs"] = json!([shard("app", "old")]);
    fs::write(repo.join("run"), manifest.to_string()).unwrap();
    run("ok", 0);
    verify(0, "");
    let result: Value =
        serde_json::from_slice(&fs::read(root.join("ok/tests.json")).unwrap()).unwrap();
    assert_eq!(result["data"]["provenance"]["input_count"], 1);
    assert_eq!(
        result["data"]["provenance"]["manifest_sha256"],
        format!("{:x}", Sha256::digest(manifest.to_string()))
    );
    assert_eq!(result["data"]["coverage"]["expected"], 1);
    fs::write(repo.join("app"), "PRIVATE").unwrap();
    verify(2, "changed tested input 'app'");
    run("drift", 3);
    fs::remove_file(repo.join("app")).unwrap();
    verify(2, "missing or unreadable tested input 'app'");
    run("absent", 3);
    fs::write(repo.join("app"), "old").unwrap();
    verify(0, "");
    fs::write(repo.join("cases"), format!("{cases}\n")).unwrap();
    verify(2, "expected_cases changed");
    symlink("app", repo.join("link")).unwrap();
    for (name, invalid) in [
        (
            "duplicate",
            json!([shard("app", "old"), shard("./app", "old")]),
        ),
        ("parent", json!([shard("../app", "old")])),
        ("symlink", json!([shard("link", "old")])),
        ("null", Value::Null),
        ("empty", json!([])),
    ] {
        manifest["inputs"] = invalid;
        fs::write(repo.join("run"), manifest.to_string()).unwrap();
        run(name, 2);
    }
}

#[test]
fn bind_the_runner_exit_and_original_sources_even_with_green_junit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (repo, criteria) = checkout(&root);
    let xml = "<testsuite><testcase name='ok'/></testsuite>";
    let hash = |text: &str| format!("{:x}", Sha256::digest(text));
    let cases = json!({"run_id":"job","task":"test","revision":criteria["revision"],"cases":[["","","ok"]]});
    let manifest = json!({"run_id":"job","task":"test","revision":criteria["revision"],
        "reports":[{"path":"report.xml","sha256":hash(xml)}]});
    fs::write(repo.join("report.xml"), xml).unwrap();
    fs::write(repo.join("run"), manifest.to_string()).unwrap();
    fs::write(repo.join("cases"), cases.to_string()).unwrap();
    let result_file = root.join("runner.json");
    let collect = |dir: &str, code, with_result| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-check"));
        cmd.current_dir(&repo)
            .args(["--require-runner", "--expected-cases", "cases"]);
        if with_result {
            cmd.arg("--runner-result").arg(&result_file);
        }
        let out = cmd
            .arg(root.join(dir))
            .args(["requirements", "obs", "run", "report.xml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(root.join(dir).join("handoff.json").exists(), code == 0);
        if code == 1 {
            let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(summary["status"], "fail");
            if dir == "red" {
                assert_eq!(summary["runner"]["exit"], 42);
            }
        }
    };
    collect("unbound", 2, false);
    collect("missing", 2, true);
    let mut record = json!({"run_id":"job","exit":0,"expected_exit":0,"timeout":null});
    let write = |v: &Value| fs::write(&result_file, v.to_string()).unwrap();
    for (dir, field, value, code) in [
        ("red", "exit", json!(42), 1),
        ("interrupted", "exit", json!(143), 1),
        ("timeout", "timeout", json!("execution"), 1),
        ("expected-red", "expected_exit", json!(42), 1),
        ("wrong-task", "run_id", json!("other"), 2),
        ("wrong-type", "exit", json!(false), 2),
        ("unknown", "status", json!("failed"), 2),
        ("null", "sources", Value::Null, 2),
        ("empty", "sources", json!([]), 2),
        (
            "unsafe",
            "sources",
            json!([{"path":"repo/report.xml","sha256":hash(xml)}]),
            2,
        ),
    ] {
        let mut bad = record.clone();
        bad[field] = value;
        write(&bad);
        collect(dir, code, true);
    }
    let mut partial = record.clone();
    partial.as_object_mut().unwrap().remove("timeout");
    write(&partial);
    collect("partial", 2, true);
    write(&record);
    collect("standalone", 0, true);
    let source = root.join("summary");
    record["sources"] = json!([{"path":"summary","sha256":hash("success")}]);
    write(&record);
    collect("missing-source", 2, true);
    fs::write(&source, "success").unwrap();
    let mut positional = record.clone();
    positional["sources"] = json!([["summary", hash("success")]]);
    write(&positional);
    collect("positional", 2, true);
    write(&record);
    collect("ok", 0, true);
    let copy = root.join("ok/runner-result.json");
    assert_eq!(fs::read(&copy).unwrap(), fs::read(&result_file).unwrap());
    let verify = |code| {
        for args in [
            vec!["--verify", "ok"],
            vec!["--require-runner", "--verify", "ok"],
        ] {
            let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(code), "{out:?}");
            assert_eq!(out.stdout.is_empty(), code != 0);
        }
    };
    verify(0);
    fs::write(&source, "failure").unwrap();
    verify(2);
    fs::write(&source, "success").unwrap();
    fs::remove_file(&result_file).unwrap();
    verify(2);
    fs::write(&result_file, format!("{record}\n")).unwrap();
    verify(2);
    fs::copy(&result_file, &copy).unwrap();
    verify(2);
    write(&record);
    verify(2);
    fs::copy(&result_file, &copy).unwrap();
    verify(0);
}

#[test]
fn require_consistent_job_records_even_when_all_hashes_match() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (repo, criteria) = checkout(&root);
    let source = |file: &str, data: &str| {
        fs::write(repo.join(file), data).unwrap();
        json!({"path":file,"sha256":format!("{:x}", Sha256::digest(data))})
    };
    let xml = source("report.xml", "<testsuite><testcase name='ok'/></testsuite>");
    let manifest =
        json!({"run_id":"job","task":"test","revision":criteria["revision"],"reports":[xml]});
    fs::write(repo.join("run"), manifest.to_string()).unwrap();
    let header = "1\tsubmitted\tjob\n2\texpect_exit\t0\n3\trun_id\tjob\n";
    let events = format!("{header}4\twait\tcapacity\n5\tstart\ttest\n6\texit\t0\n");
    let metrics = json!({"exit":0,"expected_exit":0,"timeout":null,"execution_s":1});
    let runner = json!({"run_id":"job","exit":0,"expected_exit":0,"timeout":null});
    let job = |mut result: Value, rows: &str, summary: &Value| {
        result["sources"] = json!([
            source("events", rows),
            source("metrics.json", &summary.to_string())
        ]);
        result
    };
    let collect = |dir: &str, flags: &[&str], result: Value, code| {
        fs::write(repo.join("runner"), result.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&repo)
            .args(flags)
            .args(["--runner-result", "runner"])
            .arg(root.join(dir))
            .args(["requirements", "obs", "run", "report.xml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{dir}: {out:?}");
        assert_eq!(root.join(dir).join("handoff.json").exists(), code == 0);
    };
    let verify = |dir: &str, code| {
        let out = Command::new(env!("CARGO_BIN_EXE_agent-check"))
            .current_dir(&root)
            .args(["--verify", dir, "--require-job"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
    };
    let strict = &["--require-job"];
    collect("generic", &[], runner.clone(), 0);
    verify("generic", 2);
    collect("no-sources", strict, runner.clone(), 2);
    for (name, index) in [("no-events", 0), ("no-metrics", 1)] {
        let mut partial = job(runner.clone(), &events, &metrics);
        partial["sources"].as_array_mut().unwrap().remove(index);
        collect(name, strict, partial, 2);
    }
    let mut red = metrics.clone();
    red["exit"] = json!(42);
    let failed = events.replace("\texit\t0\n", "\texit\t42\n");
    collect("contradiction", &[], job(runner.clone(), &failed, &red), 2);
    for (dir, field, value) in [
        ("bad-exit", "exit", json!(42)),
        ("bad-expectation", "expected_exit", json!(42)),
        ("bad-id", "run_id", json!("different")),
        ("bad-timeout", "timeout", json!("execution_timeout")),
        ("not-started", "execution_s", Value::Null),
    ] {
        let mut changed = metrics.clone();
        changed[field] = value;
        collect(dir, strict, job(runner.clone(), &events, &changed), 2);
    }
    for (dir, rows) in [
        ("other-run", events.replace("run_id\tjob", "run_id\tother")),
        (
            "wrong-expectation",
            events.replace("expect_exit\t0", "expect_exit\t42"),
        ),
        ("wrong-exit", failed),
        ("missing-start", format!("{header}5\texit\t0\n")),
        ("missing-exit", format!("{header}4\tstart\ttest\n")),
        ("partial-exit", events.trim_end().to_owned()),
        ("duplicate", format!("{events}7\texit\t0\n")),
        (
            "hidden-timeout",
            events.replace("6\texit", "5\texecution_timeout\ttest\n6\texit"),
        ),
    ] {
        collect(dir, strict, job(runner.clone(), &rows, &metrics), 2);
    }
    let timeout = json!({"run_id":"job","exit":124,"expected_exit":0,"timeout":"queue_timeout"});
    let rows = format!("{header}4\tqueue_timeout\tcapacity\n5\texit\t124\n");
    collect("timeout", strict, job(timeout.clone(), &rows, &timeout), 1);
    collect("good", strict, job(runner, &events, &metrics), 0);
    verify("good", 0);
    fs::write(repo.join("metrics.json"), red.to_string()).unwrap();
    verify("good", 2);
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
