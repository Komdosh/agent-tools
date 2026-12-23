use serde_json::{Value, json};
use std::{fs, process::Command};

fn fixtures() -> [Value; 4] {
    let rev = "a".repeat(40);
    let digest = format!("sha256:{}", "b".repeat(64));
    let mut records = json!([
    {"check":"ci","exit_code":0},
    {"check":"merge","merged":true},
    {"check":"artifact","digest":digest},
    {"check":"deployment","digest":digest,"healthy":true},
    {"check":"http","digest":digest,"endpoint":"/status","field":"ready","status_code":200,"present":true}
    ]);
    for (i, r) in records.as_array_mut().unwrap().iter_mut().enumerate() {
        r["source"] = json!(format!("source-{i}"));
        r["target"] = json!("stage");
        r["run_id"] = json!("demo");
        r["revision"] = json!(rev);
        r["at"] = json!("2025-01-02T00:00:00Z");
        r["url"] = json!("https://SECRET@invalid.example/?token=SECRET");
    }
    [
        json!({"schema_version":1,"revision":rev,"digest":digest,"run_id":"demo","task":"test","target":"stage","since":"2025-01-01T00:00:00Z","endpoint":"/status","field":"ready","requirements":[
 {"id":"AC-2","text":"Read API","checks":["http"]},
 {"id":"AC-1","text":"Deliver","checks":["merge","tests","ci","artifact","deployment"]}]}),
        json!({"tool":"agent-context","schema_version":1,"status":"pass","warnings":[],"sources":[{"path":"/SECRET"}],"data":{"kind":"repository","revision":rev}}),
        json!({"tool":"agent-test-results","schema_version":1,"status":"pass","warnings":[],"sources":[{"id":1,"sha256":"c".repeat(64)}],"data":{"omitted":0,"total":2,"passed":1,"failed":0,"skipped":1,"failures":[],"provenance":{"revision":rev,"run_id":"demo","matched":true,"task":"test"}}}),
        json!({"schema_version":1,"observations":records}),
    ]
}
fn run(inputs: &[Value; 4], code: i32) -> Value {
    let full = invoke(inputs, code, false);
    let brief = invoke(inputs, code, true);
    assert_eq!(
        brief.get("warnings").cloned().unwrap_or_else(|| json!([])),
        full["warnings"]
    );
    if let Some(items) = full["data"]["requirements"].as_array() {
        assert_eq!(brief["requirements"].as_array().unwrap().len(), items.len());
        for (i, r) in items.iter().enumerate() {
            let row = &brief["requirements"][i];
            for key in ["id", "status", "not_applicable"] {
                assert_eq!(row[key], r[key]);
            }
            for c in r["checks"].as_array().unwrap() {
                let key = c["check"].as_str().unwrap();
                let expected = if c["status"] == "pass" {
                    json!("pass")
                } else {
                    json!([c["status"], c["reason"]])
                };
                assert_eq!(row["checks"][key], expected);
            }
        }
    }
    full
}
fn invoke(inputs: &[Value; 4], code: i32, brief: bool) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-evidence"));
    if brief {
        cmd.arg("--brief");
    }
    for (flag, v) in ["requirements", "context", "tests", "observations"]
        .into_iter()
        .zip(inputs)
    {
        let file = dir
            .path()
            .canonicalize()
            .unwrap()
            .join(format!("SECRET-{flag}.json"));
        fs::write(&file, v.to_string()).unwrap();
        cmd.arg(format!("--{flag}")).arg(file);
    }
    let out = cmd.output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SECRET"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("SECRET"));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{result}");
    if brief {
        assert!(out.stderr.is_empty())
    } else {
        assert_eq!(result["schema_version"], 1);
        assert_eq!(result["tool"], "agent-evidence");
    }
    assert_eq!(
        result["status"],
        ["pass", "fail", "invalid", "incomplete"][code as usize]
    );
    result
}
#[test]
fn delivery_is_independent_of_api() {
    let mut f = fixtures();
    let good = run(&f, 0);
    let source = good["data"]["requirements"][1]["checks"][0]["sources"][0]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(good["sources"][source]["index"], 4);
    for (field, v, code) in [
        ("digest", json!(format!("sha256:{}", "c".repeat(64))), 3),
        ("target", json!("prod"), 3),
        ("run_id", json!("prior"), 3),
        ("revision", json!("d".repeat(40)), 3),
        ("endpoint", json!("/other"), 3),
        ("field", json!("other"), 3),
        ("at", json!("2025-01-01T01:00:00+02:00"), 3),
        ("at", json!("2999-01-01T00:00:00Z"), 3),
        ("status_code", json!(403), 1),
        ("present", json!(false), 1),
    ] {
        let mut copy = f.clone();
        copy[3]["observations"][4][field] = v;
        let r = run(&copy, code);
        let criteria = &r["data"]["requirements"];
        assert_eq!(criteria[0]["id"], "AC-1");
        assert_eq!(criteria[0]["status"], "pass");
        assert_eq!(
            criteria[1]["status"],
            if code == 3 { "unverified" } else { "fail" }
        );
    }
    f[3]["observations"].as_array_mut().unwrap().pop();
    assert_eq!(
        run(&f, 3)["data"]["requirements"][1]["checks"][0]["reason"],
        "missing observation"
    );
}
#[test]
fn reject_conflicts_keep_negatives_and_gaps() {
    let mut f = fixtures();
    let a = f[3]["observations"].as_array_mut().unwrap();
    let mut rejected = a[4].clone();
    rejected["source"] = json!("second");
    rejected["present"] = json!(false);
    a.push(rejected);
    a.remove(0);
    let r = run(&f, 2);
    assert_eq!(r["data"]["requirements"][0]["status"], "unverified");
    assert_eq!(r["data"]["requirements"][1]["status"], "fail");
    let mut f = fixtures();
    f[3]["observations"][0]["exit_code"] = json!(1);
    f[3]["observations"][4] = json!({"check":"http","url":"https://SECRET","outcome":"pass"});
    assert_eq!(run(&f, 2)["data"]["requirements"][0]["status"], "fail");
    let mut f = fixtures();
    let mut other = f[3]["observations"][2].clone();
    other["source"] = json!("other");
    other["digest"] = json!(format!("sha256:{}", "d".repeat(64)));
    f[3]["observations"].as_array_mut().unwrap().push(other);
    run(&f, 2);
}
#[test]
fn imported_results_must_prove_the_requested_run() {
    let mut f = fixtures();
    for (key, value) in [
        ("run_id", json!("prior")),
        ("task", json!("lint")),
        ("revision", json!("f".repeat(40))),
        ("matched", json!(false)),
    ] {
        let mut copy = f.clone();
        copy[2]["data"]["provenance"][key] = value;
        assert_eq!(
            run(&copy, 3)["data"]["requirements"][0]["status"],
            "unverified"
        );
    }
    f[2]["data"]["failed"] = json!(1);
    run(&f, 2);
    f[2]["data"]["passed"] = json!(0);
    f[2]["status"] = json!("fail");
    run(&f, 1);
    let mut f = fixtures();
    f[1]["data"]["revision"] = json!("f".repeat(40));
    run(&f, 3);
    f[1]["schema_version"] = json!(2);
    run(&f, 2);
}
#[test]
fn validate_waivers_and_identifiers() {
    let mut f = fixtures();
    f[0]["requirements"][0]["checks"] = json!([]);
    run(&f, 2);
    f[0]["requirements"][0]["not_applicable"] = json!("Offline installation");
    assert_eq!(
        run(&f, 0)["data"]["requirements"][1]["status"],
        "not_applicable"
    );
    f[0]["requirements"][0]["id"] = json!("AC-1");
    run(&f, 2);
    let mut f = fixtures();
    f[3]["observations"][1]["verdict"] = json!("pass");
    run(&f, 2);
}

#[test]
fn malformed_pass_cannot_prove_a_claim() {
    for (index, key, value) in [
        (2, "sources", json!([null])),
        (2, "sources", json!(["SECRET"])),
        (2, "sources", json!([{"id":2,"sha256":"c".repeat(64)}])),
        (2, "sources", json!([{"id":1,"sha256":"bad"}])),
        (2, "warnings", json!(["SECRET"])),
        (1, "warnings", json!(["SECRET"])),
        (1, "sources", json!([{"path":""}])),
        (1, "data", json!({"revision":"a".repeat(40)})),
        (
            1,
            "data",
            json!({"revision":"a".repeat(40),"kind":"workspace"}),
        ),
    ] {
        let mut f = fixtures();
        f[index][key] = value;
        let r = run(&f, 2);
        assert_eq!(r["data"]["requirements"][0]["status"], "unverified");
        if index == 2 {
            assert_eq!(r["data"]["requirements"][1]["status"], "pass");
        }
    }
    let mut f = fixtures();
    f[2]["data"]["omitted"] = json!(1);
    run(&f, 2);
    f[2]["data"].as_object_mut().unwrap().remove("omitted");
    run(&f, 2);
    f[2]["sources"] = json!([null]);
    f[2]["data"]["failed"] = json!(1);
    f[2]["data"]["passed"] = json!(0);
    assert_eq!(run(&f, 2)["data"]["requirements"][0]["status"], "fail");
}

#[test]
fn last_observation_survives_in_both_formats() {
    let mut f = fixtures();
    let records = f[3]["observations"].as_array_mut().unwrap();
    for index in records.len()..512 {
        let mut probe = records[4].clone();
        probe["source"] = json!(format!("probe-{index}"));
        records.push(probe);
    }
    records[511]["present"] = json!(false);
    let full = run(&f, 2);
    let last = &full["sources"][513];
    assert_eq!(last["index"], 511);
    assert_eq!(last["status"], "fail");
    assert_eq!(last["digest"], f[0]["digest"]);
    assert_eq!(last["revision"], f[0]["revision"]);
    assert_eq!(
        full["data"]["requirements"][1]["checks"][0]["sources"][507],
        513
    );
    let brief = invoke(&f, 2, true);
    assert_eq!(brief["observations"]["511"], json!(["http", "fail"]));
    assert_eq!(brief["warnings"], full["warnings"]);
    assert_eq!(brief["requirements"][1]["status"], "fail");
}
