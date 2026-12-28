use agent_tools::*;
use roxmltree::{Document, Node, ParsingOptions};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const TOOL: &str = "agent-test-results";
const HELP: &str = "Summarize local JUnit XML files or Gradle report directories recursively.
Example: agent-test-results --input reports --run-manifest run.json --limit 5
Pass XCTest JSON or a macOS .xcresult bundle explicitly (requires Xcode for bundles).
Repeat --input to combine tasks. Maximum 64 option/value pairs, 512 reports.
Pass task directories for large runs. Counts alone cannot prove freshness.
Optional manifest inputs bind local files to their pre-run SHA-256 digests.
--diagnostics  Group all failed attempts by category with a sample location.
--expected-cases FILE  Check exact planned JUnit cases with --run-manifest.
Use sorted source numbers and byte offsets to locate failures. See docs/reports.md.";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    run_id: String,
    revision: String,
    task: String,
    cases: Vec<[String; 3]>,
}

#[derive(Default)]
struct Reports<'a> {
    expected: HashMap<[&'a str; 3], usize>,
    outcomes: Vec<Option<usize>>,
    counts: [usize; 4],
    failures: Vec<Value>,
    diagnostics: Option<Vec<Diagnostic>>,
    warnings: BTreeSet<String>,
    invalid: bool,
    limit: usize,
    source: usize,
}

#[derive(serde::Serialize)]
struct Diagnostic {
    category: String,
    count: usize,
    source: usize,
    locator: usize,
}

fn category<'a>(kind: &'a str, exception: &str) -> &'a str {
    match exception.rsplit('.').next().unwrap_or("") {
        "AssertionError" | "AssertionFailedError" | "ComparisonFailure" => "assertion",
        "TimeoutException" | "TestTimedOutException" | "TimeoutCancellationException" => "timeout",
        "ConnectException" | "UnknownHostException" | "SocketException" => "connection",
        "ClassNotFoundException"
        | "NoClassDefFoundError"
        | "ImportError"
        | "ModuleNotFoundError" => "dependency",
        "NullPointerException" => "null_reference",
        "OutOfMemoryError" => "out_of_memory",
        _ => kind,
    }
}

#[derive(serde::Deserialize)]
struct Export {
    #[serde(rename = "testNodes")]
    nodes: Vec<TestNode>,
}
#[derive(serde::Deserialize)]
struct TestNode {
    #[serde(rename = "nodeType")]
    kind: String,
    name: String,
    result: Option<String>,
    #[serde(default)]
    children: Vec<TestNode>,
}
impl Reports<'_> {
    fn xctest(&mut self, bytes: &[u8]) -> Option<()> {
        let export: Export = serde_json::from_slice(bytes).ok()?;
        self.visit(&export.nodes, "", &mut 0, false)
    }
    fn visit(
        &mut self,
        nodes: &[TestNode],
        group: &str,
        position: &mut usize,
        parent_is_failed_case: bool,
    ) -> Option<()> {
        for node in nodes {
            let before = self.counts[1];
            let group = if node.kind == "Test Suite" {
                &node.name
            } else {
                group
            };
            let result = node.result.as_deref();
            if node.name.is_empty() {
                return None;
            }
            let is_case = node.kind == "Test Case";
            if is_case {
                let outcome = match result? {
                    "Passed" | "Expected Failure" => 0,
                    "Failed" => 1,
                    "Skipped" => 3,
                    _ => return None,
                };
                self.record(outcome, group, "", &node.name, *position, ("XCTest", ""));
                *position += 1;
            } else if matches!(node.kind.as_str(), "Repetition" | "Test Case Run") {
                self.warn("XCTest repetitions require separate exports");
            }
            let failed = result == Some("Failed");
            self.visit(&node.children, group, position, is_case && failed)?;
            let case_message = parent_is_failed_case && node.kind == "Failure Message";
            if failed && self.counts[1] == before && !case_message {
                self.reject("XCTest failure without a failed case")
            }
        }
        Some(())
    }

    fn warn(&mut self, reason: &str) {
        self.warnings
            .insert(format!("source {}: {reason}", self.source));
    }
    fn reject(&mut self, reason: &str) {
        self.invalid = true;
        self.warn(reason);
    }
    fn record(
        &mut self,
        outcome: usize,
        suite: &str,
        class: &str,
        name: &str,
        locator: usize,
        (kind, exception): (&str, &str),
    ) {
        self.counts[outcome] += 1;
        if !matches!(outcome, 1 | 2) {
            return;
        }
        if let Some(groups) = &mut self.diagnostics {
            let category = category(kind, exception);
            if let Some(group) = groups.iter_mut().find(|g| g.category == category) {
                group.count += 1;
            } else {
                groups.push(Diagnostic {
                    category: category.into(),
                    count: 1,
                    source: self.source,
                    locator,
                });
            }
        }
        if self.failures.len() < self.limit {
            let label = |s: &str| s.chars().take(128).collect::<String>();
            self.failures.push(json!({"source":self.source,"suite":label(suite),"class":label(class),"name":label(name),"locator":locator,"kind":kind}));
        }
    }
    fn declared_outcome(&mut self, n: Node<'_, '_>) -> Option<usize> {
        let mut declared = None;
        for attr in ["status", "result", "outcome"] {
            let Some(value) = n.attribute(attr) else {
                continue;
            };
            let state = match value.to_ascii_lowercase().as_str() {
                "run" | "completed" => continue,
                "passed" | "pass" | "success" => 0,
                "failed" | "failure" | "fail" => 1,
                "error" => 2,
                "notrun" | "disabled" | "skipped" | "ignored" | "suppressed" => 3,
                _ => {
                    self.reject("unknown outcome");
                    continue;
                }
            };
            if declared.is_some_and(|prev| prev != state) {
                self.reject("conflicting outcomes");
                if !matches!(state, 1 | 2) {
                    continue;
                }
            }
            declared = Some(state);
        }
        declared
    }
    fn junit(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let doc = Document::parse_with_options(
            std::str::from_utf8(bytes).map_err(|_| "expected UTF-8 XML")?,
            ParsingOptions {
                nodes_limit: 500000,
                ..Default::default()
            },
        )
        .map_err(|_| "malformed XML or over 500,000 nodes")?;
        let root = doc.root_element();
        if !matches!(root.tag_name().name(), "testsuite" | "testsuites") {
            return Err("expected testsuite or testsuites root");
        }
        // Intern suite names once so a long shared label is never hashed per case.
        let mut groups = HashMap::new();
        let mut seen = HashSet::with_capacity((doc.descendants().len() / 2).min(65536));
        let mut active = Vec::new();
        let mut stack = vec![(root, false)];
        while let Some((n, closing)) = stack.pop() {
            if !closing {
                if let Some(next) = n.next_sibling_element() {
                    stack.push((next, false));
                }
                if suite(n) {
                    stack.push((n, true));
                }
                if let Some(child) = n.first_element_child() {
                    stack.push((child, false));
                }
            }
            match closing {
                false if suite(n) => {
                    if active.len() >= 64
                        || (n != root && !suite(n.parent().ok_or("missing XML parent")?))
                    {
                        return Err("invalid suite nesting or over 64 levels");
                    }
                    let group = n.attribute("name").unwrap_or("");
                    let next_id = groups.len();
                    active.push((group, *groups.entry(group).or_insert(next_id), [0usize; 5]));
                }
                true if suite(n) => {
                    let (_, _, counts) = active.pop().ok_or("missing suite")?;
                    let consistent = match self.declared_outcome(n) {
                        Some(0) => counts[0] > 0 && counts[1] + counts[2] == 0,
                        Some(1) => counts[1] + counts[2] > 0,
                        Some(2) => counts[2] > 0,
                        Some(3) => counts[3] > 0 && counts[..3] == [0; 3],
                        _ => true,
                    };
                    if !consistent {
                        self.reject("suite outcome disagrees with cases");
                    }
                    // Disabled cases are a subset of skipped cases in the public totals.
                    let skipped = if n.has_attribute("disabled") {
                        counts[3] - counts[4]
                    } else {
                        counts[3]
                    };
                    for (attr, count) in [
                        ("tests", counts[..4].iter().sum()),
                        ("failures", counts[1]),
                        ("errors", counts[2]),
                        ("skipped", skipped),
                        ("disabled", counts[4]),
                    ] {
                        if let Some(raw) = n.attribute(attr)
                            && raw.parse::<usize>().ok() != Some(count)
                        {
                            self.reject("suite counts disagree with cases");
                        }
                    }
                    if let Some((_, _, parent)) = active.last_mut() {
                        for (sum, count) in parent.iter_mut().zip(counts) {
                            *sum += count
                        }
                    }
                }
                false if n.has_tag_name("testcase") => {
                    let parent = n.parent().ok_or("missing XML parent")?;
                    if !suite(parent) {
                        return Err("testcase outside suite");
                    }
                    let &mut (group, group_id, ref mut counts) =
                        active.last_mut().ok_or("missing suite")?;
                    let class = n.attribute("classname").unwrap_or("");
                    let name = n
                        .attribute("name")
                        .filter(|s| !s.trim().is_empty())
                        .ok_or("missing testcase name")?;
                    if !seen.insert((group_id, class, name)) {
                        self.warn("duplicate case identity")
                    }
                    let mut outcome = 0;
                    let mut kind = "pass";
                    let mut exception = "";
                    let mut retried = false;
                    for child in n.children().filter(Node::is_element) {
                        let tag = child.tag_name().name();
                        let result = match tag {
                            "failure" => 1,
                            "error" => 2,
                            "skipped" => 3,
                            "flakyFailure" | "flakyError" | "rerunFailure" | "rerunError" => {
                                retried = true;
                                self.record(
                                    if tag.ends_with("Error") { 2 } else { 1 },
                                    group,
                                    class,
                                    name,
                                    child.range().start,
                                    (tag, child.attribute("type").unwrap_or("")),
                                );
                                continue;
                            }
                            "properties" | "system-out" | "system-err" => continue,
                            _ => {
                                self.reject("unsupported case element");
                                continue;
                            }
                        };
                        if outcome != 0 {
                            self.reject("multiple outcomes");
                            if result == 3 {
                                continue;
                            }
                        }
                        outcome = result;
                        kind = tag;
                        exception = child.attribute("type").unwrap_or("");
                    }
                    // A required name is already present, so a lone attribute cannot declare a result.
                    if n.attributes().len() > 1
                        && let Some(state) = self.declared_outcome(n)
                    {
                        if outcome != 0 && outcome != state {
                            self.reject("conflicting case outcomes");
                        }
                        if outcome == 0 || (outcome == 3 && matches!(state, 1 | 2)) {
                            outcome = state;
                            kind = ["pass", "failure", "error", "skipped"][state];
                        }
                    }
                    if outcome == 3
                        && ["status", "result", "outcome"].iter().any(|&attr| {
                            n.attribute(attr)
                                .is_some_and(|s| s.eq_ignore_ascii_case("disabled"))
                        })
                    {
                        counts[4] += 1;
                    }
                    counts[outcome] += 1;
                    if !self.expected.is_empty() {
                        let identity = [group, class, name];
                        // Bound repeated work on a long shared suite label.
                        if identity.iter().any(|s| s.len() > 4096) {
                            return Err("case label over 4096 bytes");
                        }
                        if let Some(&i) = self.expected.get(&identity) {
                            let result = if retried { 1 } else { outcome };
                            if self.outcomes[i].replace(result).is_some() {
                                self.warn("duplicate case identity");
                            }
                        } else {
                            self.warn("unexpected case identity");
                        }
                    }
                    self.record(
                        outcome,
                        group,
                        class,
                        name,
                        n.range().start,
                        (kind, exception),
                    );
                }
                false
                    if matches!(
                        n.tag_name().name(),
                        "error"
                            | "failure"
                            | "skipped"
                            | "flakyFailure"
                            | "flakyError"
                            | "rerunFailure"
                            | "rerunError"
                    ) && !n
                        .parent()
                        .ok_or("missing XML parent")?
                        .has_tag_name("testcase") =>
                {
                    self.reject("outcome outside case")
                }
                _ => {}
            }
        }
        Ok(())
    }
}
fn suite(n: Node<'_, '_>) -> bool {
    matches!(n.tag_name().name(), "testsuite" | "testsuites")
}

fn collect(
    path: &Path,
    depth: usize,
    files: &mut BTreeSet<PathBuf>,
    budget: &mut usize,
) -> Result<(), &'static str> {
    *budget = budget
        .checked_sub(1)
        .ok_or("over 10,000 filesystem entries")?;
    if depth > 32 {
        return Err("over 32 directory levels");
    }
    if !safe_path(path) {
        return Err("symlink or parent traversal");
    }
    if path.is_dir() && !(depth == 0 && path.extension().is_some_and(|s| s == "xcresult")) {
        for entry in std::fs::read_dir(path).map_err(|_| "unreadable directory")? {
            collect(
                &entry.map_err(|_| "unreadable entry")?.path(),
                depth + 1,
                files,
                budget,
            )?;
        }
    } else if depth == 0 || path.extension().is_some_and(|ext| ext == "xml") {
        files.insert(
            std::env::current_dir()
                .map_err(|_| "unreadable working directory")?
                .join(path)
                .components()
                .collect(),
        );
        if files.len() > 512 {
            return Err("over 512 reports");
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    run_id: String,
    revision: String,
    task: String,
    reports: Vec<Shard>,
    #[serde(default, deserialize_with = "present_inputs")]
    inputs: Option<Vec<Shard>>,
}
// An explicit null must not silently disable the requested input check.
fn present_inputs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<Shard>>, D::Error> {
    serde::Deserialize::deserialize(d).map(Some)
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Shard {
    path: PathBuf,
    sha256: String,
}

fn manifest_files(entries: Vec<Shard>) -> Option<BTreeMap<PathBuf, String>> {
    if entries.is_empty() || entries.len() > 512 {
        return None;
    }
    let cwd = std::env::current_dir().ok()?;
    let mut files = BTreeMap::new();
    for entry in entries {
        if entry.path.is_absolute()
            || entry.path.as_os_str().is_empty()
            || !safe_path(&entry.path)
            || entry.sha256.len() != 64
            || !entry.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || files
                .insert(cwd.join(entry.path), entry.sha256.to_ascii_lowercase())
                .is_some()
        {
            return None;
        }
    }
    Some(files)
}

fn validate(
    path: &Path,
    actual: &BTreeMap<PathBuf, String>,
    reports: &mut Reports,
) -> Option<Value> {
    let manifest = read_file(path)?;
    let m: Manifest = serde_json::from_slice(&manifest).ok()?;
    for field in [&m.run_id, &m.revision, &m.task] {
        if field.is_empty()
            || field.len() > 256
            || !field
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
            || field.contains("://")
        {
            return None;
        }
    }
    let expected = manifest_files(m.reports)?;
    let mut binding = json!({"run_id":m.run_id,"task":m.task,"revision":m.revision,"matched":true});
    if let Some(inputs) = m.inputs {
        let files = manifest_files(inputs)?;
        binding["input_count"] = json!(files.len());
        binding["manifest_sha256"] = json!(format!("{:x}", Sha256::digest(&manifest)));
        let mut remaining = 128usize << 20;
        for (file, digest) in files {
            if file.try_exists().ok()? {
                let bytes = read_file(&file)?;
                remaining = remaining.checked_sub(bytes.len())?;
                if format!("{:x}", Sha256::digest(&bytes)) == digest {
                    continue;
                }
            }
            reports
                .warnings
                .insert("manifest: missing or changed tested input".into());
            return Some(Value::Null);
        }
    }
    if &expected != actual || actual.len() != reports.source {
        reports
            .warnings
            .insert("manifest: missing, unexpected or mismatched report".into());
        return Some(Value::Null);
    }
    Some(binding)
}

fn export_bundle(path: &Path) -> Option<Vec<u8>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    capture(
        std::process::Command::new("/usr/bin/xcrun")
            .args(["xcresulttool", "get", "test-results", "tests", "--path"])
            .arg(path),
    )
}
fn main() {
    let mut reports = Reports {
        limit: 10,
        ..Default::default()
    };
    let mut files = BTreeSet::new();
    let mut budget = 10000;
    let mut inputs = 0;
    let mut manifest = None;
    let mut inventory = None;
    let mut actual = BTreeMap::new();
    for (flag, value) in args(
        TOOL,
        HELP,
        &[
            "--input",
            "--limit",
            "--run-manifest",
            "--diagnostics",
            "--expected-cases",
        ],
    ) {
        match flag.as_str() {
            "--diagnostics" => reports.diagnostics = Some(Vec::new()),
            "--expected-cases" => {
                let bytes = read_file(Path::new(&value)).unwrap_or_else(|| invalid(TOOL));
                let plan: Expected =
                    serde_json::from_slice(&bytes).unwrap_or_else(|_| invalid(TOOL));
                if inventory.is_some() || plan.cases.is_empty() || plan.cases.len() > 100_000 {
                    invalid(TOOL);
                }
                inventory = Some((plan, format!("{:x}", Sha256::digest(&bytes))));
            }
            "--run-manifest" => {
                if manifest.replace(value).is_some() {
                    invalid(TOOL)
                }
            }
            "--input" => {
                inputs += 1;
                let mut selected = BTreeSet::new();
                let result = collect(Path::new(&value), 0, &mut selected, &mut budget);
                if let Err(reason) = result.and_then(|_| {
                    if files.len() + selected.difference(&files).count() > 512 {
                        Err("over 512 reports")
                    } else {
                        Ok(())
                    }
                }) {
                    reports.invalid = true;
                    reports.warnings.insert(format!("input {inputs}: {reason}"));
                } else if selected.is_empty() {
                    reports
                        .warnings
                        .insert(format!("input {inputs}: no reports"));
                } else {
                    files.extend(selected)
                }
            }
            _ => {
                reports.limit = value
                    .parse()
                    .ok()
                    .filter(|n| *n <= 100)
                    .unwrap_or_else(|| invalid(TOOL))
            }
        }
    }
    if inputs == 0 {
        invalid(TOOL)
    }
    if let Some((plan, _)) = &inventory {
        if manifest.is_none() {
            invalid(TOOL);
        }
        for (i, case) in plan.cases.iter().enumerate() {
            if case[2].trim().is_empty()
                || case.iter().any(|s| s.len() > 4096)
                || reports
                    .expected
                    .insert(case.each_ref().map(String::as_str), i)
                    .is_some()
            {
                invalid(TOOL);
            }
        }
        reports.outcomes.resize(plan.cases.len(), None);
    }
    let mut sources = vec![];
    let mut remaining = 128usize << 20;
    let mut junit_files = HashSet::new();
    for path in files {
        let metadata = path.metadata();
        let bundle = path.extension().is_some_and(|s| s == "xcresult")
            && metadata.as_ref().is_ok_and(|m| m.is_dir());
        let apple = bundle || path.extension().is_some_and(|s| s == "json");
        if !apple
            && let Ok(meta) = &metadata
            && meta.is_file()
            && !junit_files.insert((meta.dev(), meta.ino()))
        {
            continue;
        }
        reports.source += 1;
        let mut source = json!({"id":reports.source});
        if metadata.is_err() {
            reports.warn("missing report")
        } else if bundle && collect(&path, 1, &mut BTreeSet::new(), &mut budget).is_err() {
            reports.reject("unsafe or excessive bundle");
        } else if let Some(bytes) = (if bundle {
            export_bundle(&path)
        } else {
            read_file(&path)
        })
        .filter(|b| b.len() <= remaining)
        {
            remaining -= bytes.len();
            let hash = format!("{:x}", Sha256::digest(&bytes));
            source["sha256"] = json!(hash);
            actual.insert(path, hash);
            let before = reports.counts;
            let parsed = if apple {
                if inventory.is_some() {
                    reports.reject("expected cases require JUnit XML");
                }
                reports.xctest(&bytes).ok_or("invalid XCTest report")
            } else {
                reports.junit(&bytes)
            };
            if let Err(reason) = parsed {
                reports.reject(reason)
            } else if reports.counts == before {
                reports.warn("empty report")
            }
        } else if bundle {
            reports.warn("Xcode xcresulttool unavailable or bundle unreadable")
        } else {
            reports.reject("unreadable report or over 16 MiB per file / 128 MiB per run")
        }
        sources.push(source);
    }
    let mut provenance = Value::Null;
    if let Some(path) = manifest {
        if let Some(binding) = validate(Path::new(&path), &actual, &mut reports) {
            provenance = binding
        } else {
            reports.invalid = true;
            reports
                .warnings
                .insert("manifest: invalid or unreadable".into());
        }
    }
    let [passed, failures, errors, skipped] = reports.counts;
    let failed = failures + errors;
    let mut data = json!({
        "total":passed+failed+skipped, "passed":passed, "failed":failed, "skipped":skipped,
        "omitted":failed-reports.failures.len(), "provenance":provenance
    });
    if let Some((plan, hash)) = &inventory
        && reports.warnings.is_empty()
    {
        if provenance["run_id"] != plan.run_id
            || provenance["revision"] != plan.revision
            || provenance["task"] != plan.task
        {
            reports
                .warnings
                .insert("expected cases: run mismatch".into());
        } else {
            let mut missing = vec![];
            let mut failed_cases = vec![];
            let mut skipped_cases = vec![];
            for (i, outcome) in reports.outcomes.iter().enumerate() {
                match outcome {
                    None => missing.push(i),
                    Some(0) => (),
                    Some(3) => skipped_cases.push(i),
                    _ => failed_cases.push(i),
                }
            }
            if !missing.is_empty() || !skipped_cases.is_empty() {
                reports
                    .warnings
                    .insert("expected cases: missing or skipped".into());
            }
            data["coverage"] = json!({"sha256":hash,"expected":plan.cases.len()});
            for (key, indexes) in [
                ("missing", missing),
                ("failed", failed_cases),
                ("skipped", skipped_cases),
            ] {
                data["coverage"][key] = if brief() {
                    let count = indexes.len();
                    let shown = count.min(5);
                    json!({"count":count,"sample":&indexes[..shown],"omitted":count-shown})
                } else {
                    json!(indexes)
                };
            }
        }
    }
    if passed + failed == 0 {
        reports.warnings.insert("no executed tests".into());
    }
    let code = if reports.invalid {
        2
    } else if failed > 0 {
        1
    } else if !reports.warnings.is_empty() {
        3
    } else {
        0
    };
    if let Some(groups) = reports.diagnostics {
        data["diagnostics"] = json!(groups);
    }
    if brief() {
        data["reports"] = json!(sources.len());
        for case in &mut reports.failures {
            case.as_object_mut().unwrap().retain(|_, value| value != "");
        }
    }
    if !brief() || !reports.failures.is_empty() {
        data["failures"] = Value::Array(reports.failures);
    }
    emit(
        TOOL,
        code,
        data,
        reports.warnings.into_iter().collect(),
        sources,
    )
}
