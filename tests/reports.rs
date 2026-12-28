use serde_json::Value;
use std::{fs, path::Path, process::Command};
fn run(dir: &Path, args: &[&str], code: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-test-results"));
    cmd.current_dir(dir).args(args);
    let out = cmd.output().unwrap();
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{result}");
    for data in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(data).contains("PRIVATE"))
    }
    let short = cmd.arg("--brief").output().unwrap();
    assert_eq!(out.status, short.status);
    assert!(short.stderr.is_empty());
    let brief: Value = serde_json::from_slice(&short.stdout).unwrap();
    assert_eq!(brief["status"], result["status"]);
    assert_eq!(brief["diagnostics"], result["data"]["diagnostics"]);
    if let Some(full) = result["data"].get("coverage") {
        let summary = &brief["coverage"];
        assert_eq!(summary["sha256"], full["sha256"]);
        assert_eq!(summary["expected"], full["expected"]);
        for key in ["failed", "skipped", "missing"] {
            let indexes = full[key].as_array().unwrap();
            let sample = &indexes[..indexes.len().min(5)];
            assert_eq!(summary[key]["count"], indexes.len());
            assert_eq!(summary[key]["sample"], serde_json::json!(sample));
            assert_eq!(summary[key]["omitted"], indexes.len() - sample.len());
        }
    } else {
        assert!(brief.get("coverage").is_none());
    }
    assert_eq!(
        brief
            .get("warnings")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
        result["warnings"]
    );
    assert!(!String::from_utf8_lossy(&short.stdout).contains("PRIVATE"));
    for k in [
        "total",
        "passed",
        "failed",
        "skipped",
        "omitted",
        "provenance",
    ] {
        assert_eq!(brief[k], result["data"][k]);
    }
    if let Some(items) = result["data"]["failures"].as_array() {
        assert_eq!(
            brief["failures"].as_array().map_or(0, Vec::len),
            items.len()
        );
        for (i, item) in items.iter().enumerate() {
            for (key, value) in item.as_object().unwrap() {
                if value != "" {
                    assert_eq!(brief["failures"][i][key], *value);
                }
            }
        }
    }
    result
}
#[test]
fn nested_tasks_and_retries() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("module")).unwrap();
    let xml = r#"<testsuites tests="2" failures="1" errors="1"><testsuite name="finder" tests="2"><testcase name="find[1]"><failure>PRIVATE</failure></testcase><testcase name="find[2]"><error/></testcase></testsuite></testsuites>"#;
    fs::write(p.join("module/PRIVATE.xml"), xml).unwrap();
    fs::write(p.join("unit.xml"),r#"<testsuite tests="1" failures="0"><testcase name="render"><flakyFailure/></testcase></testsuite>"#).unwrap();
    let result = run(p, &["--input", ".", "--input", "module", "--limit", "1"], 1);
    let data = &result["data"];
    assert_eq!(data["total"], 4);
    assert_eq!(data["failed"], 3);
    assert_eq!(data["omitted"], 2);
    let failure = &data["failures"][0];
    assert_eq!(failure["suite"], "finder");
    assert_eq!(failure["name"], "find[1]");
    assert_eq!(failure["locator"], xml.find("<testcase").unwrap());
    assert_eq!(result["sources"].as_array().unwrap().len(), 2);
}
#[test]
fn counts_and_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    for (count, name, code) in [(2, "b", 0), (2, "a", 3), (3, "b", 2)] {
        fs::write(dir.path().join("unit.xml"),format!(r#"<testsuite tests="{count}"><testcase name="a"/><testcase name="{name}"/></testsuite>"#)).unwrap();
        run(dir.path(), &["--input", "unit.xml"], code);
    }
}
#[test]
fn incomplete_and_malformed() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let args = ["--input", "."];
    run(p, &args, 3);
    fs::write(
        p.join("skip.xml"),
        r#"<testsuite><testcase name="late"><skipped/></testcase></testsuite>"#,
    )
    .unwrap();
    run(p, &args, 3);
    fs::write(
        p.join("ok.xml"),
        r#"<testsuite><testcase name="ok"><system-out>PRIVATE</system-out></testcase></testsuite>"#,
    )
    .unwrap();
    let bad = p.join("bad.xml");
    for xml in ["<testsuite>", "garbage", "<testsuite tests='9'/>"] {
        fs::write(&bad, xml).unwrap();
        assert_eq!(run(p, &args, 2)["data"]["passed"], 1);
    }
    fs::File::create(&bad).unwrap().set_len(16777217).unwrap();
    run(p, &args, 2);
    fs::remove_file(&bad).unwrap();
    std::os::unix::fs::symlink("ok.xml", &bad).unwrap();
    run(p, &args, 2);
}
#[test]
fn manifest_exact_match_only() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let xml = "<testsuite><testcase name='ok'/></testsuite>";
    fs::write(p.join("ok.xml"), xml).unwrap();
    let args = ["--input", ".", "--run-manifest", "run.json"];
    let mut m = serde_json::json!({"run_id":"build-1","revision":"r1","task":"test","reports":[{"path":"ok.xml","sha256":format!("{:x}",Sha256::digest(xml))}]});
    fs::write(p.join("run.json"), m.to_string()).unwrap();
    assert_eq!(run(p, &args, 0)["data"]["provenance"]["matched"], true);
    fs::write(p.join("ok.xml"), format!("{xml}\n")).unwrap();
    assert!(run(p, &args, 3)["data"]["provenance"].is_null());
    fs::write(p.join("ok.xml"), xml).unwrap();
    m["reports"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"path":"missing.xml","sha256":"0".repeat(64)}));
    fs::write(p.join("run.json"), m.to_string()).unwrap();
    run(p, &args, 3);
    fs::write(p.join("run.json"), "{").unwrap();
    run(p, &args, 2);
}
#[test]
fn junit_aliases_count_once_and_cannot_supply_two_shards() {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let xml = "<testsuite><testcase name='ok'/></testsuite>";
    let original = p.join("one.xml");
    let alias = p.join("other.xml");
    fs::write(&original, xml).unwrap();
    fs::hard_link(&original, &alias).unwrap();
    for path in ["one.xml", "./one.xml", "other.xml", "ONE.XML"] {
        if p.join(path).exists() {
            let result = run(p, &["--input", "one.xml", "--input", path], 0);
            assert_eq!(result["data"]["total"], 1);
            assert_eq!(result["sources"].as_array().unwrap().len(), 1);
        }
    }
    let hash = format!("{:x}", Sha256::digest(xml));
    let manifest = json!({"run_id":"run","revision":"rev","task":"test","reports":[
        {"path":"one.xml","sha256":hash},{"path":"other.xml","sha256":hash}
    ]});
    fs::write(p.join("run.json"), manifest.to_string()).unwrap();
    let args = ["--input", ".", "--run-manifest", "run.json"];
    let result = run(p, &args, 3);
    assert_eq!(result["data"]["passed"], 1);
    assert!(result["data"]["provenance"].is_null());
    fs::remove_file(&alias).unwrap();
    fs::write(&alias, xml).unwrap();
    let result = run(p, &args, 0);
    assert_eq!(result["data"]["passed"], 2);
    assert_eq!(result["data"]["provenance"]["matched"], true);
}
#[test]
fn xctest_export() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let export = r#"{"testNodes":[{"name":"ShopTests","nodeType":"Test Suite","result":"Failed","children":[{"name":"testReady()","nodeType":"Test Case","result":"Passed"},{"name":"testBusy()","nodeType":"Test Case","result":"Failed","children":[{"name":"PRIVATE","nodeType":"Failure Message"}]},{"name":"testSlow()","nodeType":"Test Case","result":"Skipped"}]}]}"#;
    fs::write(p.join("x.json"), export).unwrap();
    let result = run(p, &["--input", "x.json"], 1);
    let data = &result["data"];
    assert_eq!(data["total"], 3);
    assert_eq!(data["passed"], 1);
    assert_eq!(data["skipped"], 1);
    assert_eq!(data["failed"], 1);
    assert_eq!(data["failures"][0]["name"], "testBusy()");
    fs::write(p.join("x.json"), export.replace("Failed", "unknown")).unwrap();
    run(p, &["--input", "x.json"], 2);
}
#[test]
fn xctest_failed_message_belongs_only_to_its_failed_case() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let read = |nodes: Value, code| {
        let export = json!({"testNodes": nodes});
        fs::write(dir.path().join("x.json"), export.to_string()).unwrap();
        run(dir.path(), &["--input", "x.json"], code)
    };
    let message = json!({"name":"PRIVATE","nodeType":"Failure Message","result":"Failed"});
    let mut case = json!({
        "name":"testBusy()", "nodeType":"Test Case", "result":"Failed", "children":[message]
    });
    let result = read(json!([case]), 1);
    assert_eq!(result["status"], "fail");
    assert_eq!(result["warnings"], json!([]));
    assert_eq!(result["data"]["total"], 1);
    assert_eq!(result["data"]["failed"], 1);
    assert_eq!(result["data"]["failures"][0]["name"], "testBusy()");

    read(json!([message]), 2);
    read(json!([case, message]), 2);
    for outcome in ["Passed", "Skipped", "Expected Failure"] {
        case["result"] = json!(outcome);
        read(json!([case]), 2);
    }
}
#[cfg(not(target_os = "macos"))]
#[test]
fn unavailable_xcode() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("shop.xcresult")).unwrap();
    let result = run(dir.path(), &["--input", "shop.xcresult"], 3);
    assert!(result["warnings"].to_string().contains("xcresulttool"));
}
#[test]
fn attribute_outcomes_and_empty_selection() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("empty")).unwrap();
    for (attr, code) in [
        ("status='failed'", 1),
        ("result='failed'", 1),
        ("result='unknown'", 2),
        ("status='passed'", 3),
    ] {
        fs::write(
            p.join("t.xml"),
            format!("<testsuite><testcase name='case' {attr}/></testsuite>"),
        )
        .unwrap();
        run(p, &["--input", "t.xml", "--input", "empty"], code);
    }
    fs::write(
        p.join("t.xml"),
        "<testsuite><testcase name='case'/><rerunError/></testsuite>",
    )
    .unwrap();
    run(p, &["--input", "t.xml"], 2);
}
#[test]
fn suite_and_case_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for (xml, code, failed) in [
        (
            r#"<testsuite status="failed"><testcase name="ok"/></testsuite>"#,
            2,
            0,
        ),
        (
            r#"<testsuite><testcase name="ok"/><testsuite result="failed"/></testsuite>"#,
            2,
            0,
        ),
        (
            r#"<testsuite><testcase name="good"/><testcase name="bad" outcome="failed"/></testsuite>"#,
            1,
            1,
        ),
        (
            r#"<testsuite outcome="unknown"><testcase name="ok"/></testsuite>"#,
            2,
            0,
        ),
        (
            r#"<testsuite outcome="failed"><testcase name="bad"><failure/></testcase></testsuite>"#,
            1,
            1,
        ),
        (
            r#"<testsuite><testcase name="bad" status="passed" result="failed"/></testsuite>"#,
            2,
            1,
        ),
        (
            r#"<testsuite tests="2" disabled="0" skipped="1"><testcase name="ok"/><testcase name="slow"><skipped/></testcase></testsuite>"#,
            0,
            0,
        ),
        (
            r#"<testsuite tests="3" disabled="1" skipped="1"><testcase name="ok"/><testcase name="slow"><skipped/></testcase><testcase name="off" status="disabled"/></testsuite>"#,
            0,
            0,
        ),
    ] {
        fs::write(p.join("t.xml"), xml).unwrap();
        let data = &run(p, &["--input", "t.xml"], code)["data"];
        assert_eq!(data["failed"], failed);
        if failed == 1 {
            assert_eq!(data["failures"][0]["name"], "bad");
        }
    }
}

#[test]
fn nested_suites_keep_identity_and_traversal_order() {
    let dir = tempfile::tempdir().unwrap();
    let xml = r#"<testsuites tests="4" failures="2">
        <testsuite name="outer" tests="3">
            <testcase name="first"/>
            <testsuite name="inner"><testcase name="first"><failure/></testcase></testsuite>
            <!-- resume the parent suite -->
            <testcase name="last" status="Failed"/>
        </testsuite>
        <testsuite name="outer"><testcase name="first"/></testsuite>
    </testsuites>"#;
    fs::write(dir.path().join("cases.xml"), xml).unwrap();
    let result = run(dir.path(), &["--input", "cases.xml"], 1);
    let failures = &result["data"]["failures"];
    assert_eq!(failures[0]["suite"], "inner");
    assert_eq!(failures[1]["suite"], "outer");
    assert_eq!(failures[1]["name"], "last");
    assert_eq!(
        result["warnings"],
        serde_json::json!(["source 1: duplicate case identity"])
    );
}

#[test]
fn large_gradle_run_names_first_rejected_input_and_accepts_directories() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let task = "module/build/test-results/test";
    fs::create_dir_all(p.join(task)).unwrap();
    let xml = "<testsuite><testcase name='ok'/></testsuite>";
    let paths: Vec<_> = (1..=121)
        .map(|i| format!("{task}/PRIVATE-{i}.xml"))
        .collect();
    let mut args = vec!["--run-manifest", "run.json"];
    let mut reports = Vec::new();
    for path in &paths {
        fs::write(p.join(path), xml).unwrap();
        args.extend(["--input", path]);
        reports
            .push(serde_json::json!({"path":path,"sha256":format!("{:x}", Sha256::digest(xml))}));
    }
    let manifest =
        serde_json::json!({"run_id":"run","revision":"rev","task":"test","reports":reports});
    fs::write(p.join("run.json"), manifest.to_string()).unwrap();
    let error = run(p, &args, 2)["warnings"].to_string();
    assert!(
        error.contains("--input 64 of 121") && error.contains("directories"),
        "{error}"
    );
    let result = run(p, &["--input", task, "--run-manifest", "run.json"], 0);
    assert_eq!(result["data"]["total"], 121);
    assert_eq!(result["data"]["provenance"]["matched"], true);
    fs::write(p.join("PRIVATE.xml"), "<testsuite>").unwrap();
    let result = run(p, &["--input", task, "--input", "PRIVATE.xml"], 2);
    assert!(
        result["warnings"]
            .to_string()
            .contains("source 1: malformed XML")
    );
}

#[test]
fn diagnostics_group_across_reports_before_the_display_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let first = r#"<testsuite><testcase name="first"><flakyError type="java.util.concurrent.TimeoutException" message="PRIVATE">PRIVATE</flakyError></testcase></testsuite>"#;
    let second = r#"<testsuite><testcase name="second"><failure type="TestTimedOutException"/></testcase><testcase name="third"><error type="PRIVATE"/></testcase></testsuite>"#;
    fs::write(p.join("a.xml"), first).unwrap();
    fs::write(p.join("b.xml"), second).unwrap();
    fs::write(
        p.join("c.json"),
        r#"{"testNodes":[{"name":"busy","nodeType":"Test Case","result":"Failed"}]}"#,
    )
    .unwrap();
    let mut args = vec!["--input", ".", "--limit", "0", "--input", "c.json"];
    let plain = run(p, &args, 1);
    assert!(plain["data"].get("diagnostics").is_none());
    args.push("--diagnostics");
    let mut result = run(p, &args, 1);
    assert_eq!(result["data"]["omitted"], 4);
    let groups = result["data"]
        .as_object_mut()
        .unwrap()
        .remove("diagnostics")
        .unwrap();
    assert_eq!(
        groups,
        serde_json::json!([
            {"category":"timeout","count":2,"source":1,"locator":first.find("<flakyError").unwrap()},
            {"category":"error","count":1,"source":2,"locator":second.rfind("<testcase").unwrap()},
            {"category":"XCTest","count":1,"source":3,"locator":0},
        ])
    );
    assert_eq!(plain, result);
    fs::write(p.join("bad.xml"), "<").unwrap();
    assert_eq!(run(p, &args, 2)["data"]["failed"], 4);
    args.push("--diagnostics");
    assert_eq!(run(p, &args, 2)["data"], serde_json::json!({}));
}

fn report_run(p: &Path, id: &str, cases: Value, xml: &str) {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let mut run = json!({"run_id":id,"revision":"a".repeat(40),"task":"test","cases":cases});
    fs::write(p.join("cases.json"), run.to_string()).unwrap();
    fs::write(p.join("report.xml"), xml).unwrap();
    run.as_object_mut().unwrap().remove("cases");
    run["reports"] = json!([{"path":"report.xml","sha256":format!("{:x}",Sha256::digest(xml))}]);
    fs::write(p.join("run.json"), run.to_string()).unwrap();
}

const STRICT: &[&str] = &[
    "--input",
    ".",
    "--run-manifest",
    "run.json",
    "--expected-cases",
    "cases.json",
    "--limit",
    "0",
];

#[test]
fn brief_samples_each_gap_while_full_coverage_keeps_every_index() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let cases: Vec<_> = (0..30).map(|i| json!(["", "", i.to_string()])).collect();
    let mut xml = String::from("<testsuite>");
    for i in 0..20 {
        let outcome = if i < 10 { "failed" } else { "skipped" };
        xml.push_str(&format!("<testcase name='{i}' status='{outcome}'/>"));
    }
    xml.push_str("</testsuite>");
    report_run(dir.path(), "first", json!(cases), &xml);
    let result = run(dir.path(), STRICT, 1);
    let coverage = &result["data"]["coverage"];
    for (key, start) in [("failed", 0), ("skipped", 10), ("missing", 20)] {
        assert_eq!(
            coverage[key],
            json!((start..start + 10).collect::<Vec<_>>())
        );
    }
}

#[test]
fn expected_cases_check_every_gap_even_after_failure() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let cases: Vec<_> = (0..5000)
        .map(|i| json!(["S", "C", format!("case[{i}]")]))
        .collect();
    let mut xml = String::from("<testsuite name='S'>");
    for i in 0..5000 {
        let result = if i == 1234 {
            "<error type='ConnectException'/>"
        } else {
            ""
        };
        xml.push_str(&format!(
            "<testcase classname='C' name='case[{i}]'>{result}</testcase>"
        ));
    }
    xml.push_str("</testsuite>");
    report_run(p, "first", json!(cases), &xml);
    let first = run(p, STRICT, 1);
    let gaps = &first["data"]["coverage"]["failed"];
    assert_eq!(gaps, &json!([1234]));
    assert_eq!(first["data"]["omitted"], 1);
    assert_eq!(first["data"]["passed"], 4999);
    let retry = tempfile::tempdir().unwrap();
    let subset = json!([cases[gaps[0].as_u64().unwrap() as usize]]);
    report_run(
        retry.path(),
        "retry",
        subset.clone(),
        "<testsuite name='S'><testcase classname='C' name='case[1234]'/></testsuite>",
    );
    let second = run(retry.path(), STRICT, 0);
    assert_eq!(second["data"]["passed"], 1);
    assert_eq!(second["data"]["coverage"]["failed"], json!([]));
    report_run(
        retry.path(),
        "retry",
        subset,
        "<testsuite name='S'><testcase classname='C' name='case[1235]'/></testsuite>",
    );
    assert!(run(retry.path(), STRICT, 3)["data"]["coverage"].is_null());
}

#[test]
fn expected_cases_do_not_credit_skips_missing_or_retried_tests() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let cases = json!([["", "", "a"], ["", "", "b"], ["", "", "PRIVATE"]]);
    let xml = "<testsuite><testcase name='a'/><testcase name='b' status='disabled'/></testsuite>";
    report_run(p, "first", cases.clone(), xml);
    run(p, &STRICT[..4], 0);
    let data = &run(p, STRICT, 3)["data"];
    assert_eq!(data["coverage"]["skipped"], json!([1]));
    assert_eq!(data["coverage"]["missing"], json!([2]));
    report_run(
        p,
        "second",
        cases,
        &xml.replace("name='a'/>", "name='a'><flakyError/></testcase>"),
    );
    let data = &run(p, STRICT, 1)["data"];
    assert_eq!(data["coverage"]["failed"], json!([0]));
    assert_eq!(data["coverage"]["skipped"], json!([1]));
    assert_eq!(data["coverage"]["missing"], json!([2]));
}

#[test]
fn expected_cases_reject_stale_or_ambiguous_evidence() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let cases = json!([["", "", "a"]]);
    let xml = "<testsuite><testcase name='a'/></testsuite>";
    report_run(p, "first", cases.clone(), xml);
    let read =
        |file: &str| serde_json::from_slice::<Value>(&fs::read(p.join(file)).unwrap()).unwrap();
    let manifest = read("run.json");
    for key in ["run_id", "revision", "task"] {
        let mut stale = manifest.clone();
        stale[key] = json!("other");
        fs::write(p.join("run.json"), stale.to_string()).unwrap();
        assert!(run(p, STRICT, 3)["data"]["coverage"].is_null());
    }
    fs::write(p.join("run.json"), manifest.to_string()).unwrap();
    fs::write(p.join("report.xml"), format!("{xml}\n")).unwrap();
    assert!(run(p, STRICT, 3)["data"]["coverage"].is_null());
    fs::write(p.join("report.xml"), xml).unwrap();
    fs::write(p.join("stale.xml"), xml).unwrap();
    assert!(run(p, STRICT, 3)["data"]["coverage"].is_null());
    let mut both = manifest.clone();
    both["reports"]
        .as_array_mut()
        .unwrap()
        .push(manifest["reports"][0].clone());
    both["reports"][1]["path"] = json!("stale.xml");
    fs::write(p.join("run.json"), both.to_string()).unwrap();
    assert!(run(p, STRICT, 3)["data"]["coverage"].is_null());
    fs::remove_file(p.join("stale.xml")).unwrap();
    for invalid in [
        json!([]),
        json!([["", "", "a"], ["", "", "a"]]),
        json!([["", "", " "]]),
    ] {
        report_run(p, "first", invalid, xml);
        run(p, STRICT, 2);
    }
    report_run(p, "first", cases, xml);
    run(p, &["--input", ".", "--expected-cases", "cases.json"], 2);
    let mut duplicate = STRICT.to_vec();
    duplicate.extend(["--expected-cases", "cases.json"]);
    run(p, &duplicate, 2);
}

#[test]
fn expected_cases_match_exact_labels_and_order_independent_of_report_order() {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let prefix = "x".repeat(150);
    let xml = format!(
        "<testsuite name='S'><testcase classname='A' name='{prefix}1'/><testcase classname='B' name='{prefix}1'/></testsuite>"
    );
    report_run(
        p,
        "run",
        json!([
            ["S", "B", format!("{prefix}1")],
            ["S", "A", format!("{prefix}2")]
        ]),
        &xml,
    );
    run(p, STRICT, 3);
    report_run(
        p,
        "run",
        json!([
            ["S", "B", format!("{prefix}1")],
            ["S", "A", format!("{prefix}1")]
        ]),
        &xml,
    );
    assert_eq!(
        run(p, STRICT, 0)["data"]["coverage"],
        json!({
            "sha256":format!("{:x}",Sha256::digest(fs::read(p.join("cases.json")).unwrap())),
            "expected":2, "failed":[], "skipped":[], "missing":[]
        })
    );
}
