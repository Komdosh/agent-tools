use agent_tools::read_file;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const STATES: [&str; 4] = ["pass", "fail", "invalid", "incomplete"];
const USAGE: &str =
    "agent-check [--expected-cases FILE] [--runner-result FILE] [--require-runner|--require-job] OUT CRITERIA OBSERVATIONS MANIFEST REPORT...
Run at the checkout root. Use a fresh directory outside it.
Use --expected-cases for exact JUnit coverage. Include inputs in MANIFEST to bind tested files.
Bind a trusted runner result with run_id, exit, expected_exit, timeout and optional sources.
agent-check --verify OUT [--require-runner|--require-job]
Use --require-runner to reject evidence without a bound runner result.
Use --require-job to also require matching events and metrics.json sources.
Recheck a trusted, successful handoff from any directory without changing OUT.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    checkout: PathBuf,
    criteria: String,
    observations: String,
    manifest: String,
    reports: Vec<String>,
    // Keep the serialized inputs digest identical for older handoffs.
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_cases: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runner_result: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    inputs: Inputs,
    sha256: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Runner {
    run_id: String,
    exit: u8,
    expected_exit: u8,
    timeout: Value,
    #[serde(default, deserialize_with = "present")]
    sources: Option<Vec<Source>>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Deserialize::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct JobMetrics {
    exit: u8,
    expected_exit: u8,
    timeout: Value,
    #[serde(default, deserialize_with = "present")]
    run_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    execution_s: Option<Value>,
}

fn matching_metrics(bytes: &[u8], record: &Runner) -> bool {
    bytes.trim_ascii_start().starts_with(b"{")
        && serde_json::from_slice::<JobMetrics>(bytes).is_ok_and(|m| {
            m.exit == record.exit
                && m.expected_exit == record.expected_exit
                && m.timeout == record.timeout
                && m.run_id.is_none_or(|id| id == record.run_id)
                && (record.exit != 0
                    || m.execution_s
                        .is_none_or(|t| t.as_f64().is_some_and(|s| s >= 0.0)))
        })
}

fn matching_events(bytes: &[u8], record: &Runner) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(text) = text.strip_suffix('\n') else {
        return false;
    };
    let mut rows = text.split('\n').enumerate();
    let mut started = false;
    let mut timeout = None;
    while let Some((index, line)) = rows.next() {
        let mut fields = line.split('\t');
        let (Some(stamp), Some(phase), Some(value), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return false;
        };
        if !stamp.parse::<f64>().is_ok_and(f64::is_finite) || value.is_empty() {
            return false;
        }
        match (index, phase) {
            (0, "submitted") if value == "job" => (),
            (1, "expect_exit") if value == record.expected_exit.to_string() => (),
            (2, "run_id") if value == record.run_id => (),
            (0..=2, _) => return false,
            (_, "exit") => {
                return rows.next().is_none()
                    && value == record.exit.to_string()
                    && (started || record.exit != 0)
                    && timeout == record.timeout.as_str();
            }
            _ if timeout.is_some() => return false,
            (_, "wait" | "acquired" | "blocked" | "rerouted") if !started => (),
            (_, "start") if !started => started = true,
            (_, "queue_timeout") if !started => timeout = Some(phase),
            (_, "execution_timeout") if started => timeout = Some(phase),
            _ => return false,
        }
    }
    false
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    path: String,
    sha256: String,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn runner_result(path: &Path, out: &Path, verify: bool, require_job: bool) -> io::Result<Runner> {
    let invalid = || io::Error::other("missing or invalid runner result");
    let bytes = read_file(path)
        .filter(|b| b.len() <= 16 * 1024)
        .ok_or_else(invalid)?;
    let record: Runner = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    // Serde also accepts positional arrays for structs. Require named fields throughout.
    let shape: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !shape.is_object()
        || shape["sources"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| !r.is_object()))
        || !(record.timeout.is_null() || record.timeout.as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(invalid());
    }
    let mut names = BTreeSet::new();
    if let Some(sources) = &record.sources {
        let parent = path.parent().ok_or_else(invalid)?;
        if !(1..=8).contains(&sources.len()) {
            return Err(invalid());
        }
        for source in sources {
            let name = source.path.as_str();
            if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name)
                || !names.insert(name)
            {
                return Err(invalid());
            }
            let data = read_file(&parent.join(name))
                .filter(|b| digest(b) == source.sha256)
                .ok_or_else(|| io::Error::other("missing or changed runner source"))?;
            if (name == "events" && !matching_events(&data, &record))
                || (name == "metrics.json" && !matching_metrics(&data, &record))
            {
                return Err(io::Error::other(format!(
                    "runner result disagrees with {name}"
                )));
            }
        }
    }
    if names.contains("events") != names.contains("metrics.json")
        || (require_job && !names.contains("events"))
    {
        return Err(io::Error::other(
            "job requires both events and metrics.json sources",
        ));
    }
    if !verify {
        create(&out.join("runner-result.json"))?.write_all(&bytes)?;
    }
    Ok(record)
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_file(path).ok_or_else(|| {
        let name = path.file_name().unwrap_or_default();
        io::Error::other(format!("missing, unsafe or unreadable file: {name:?}"))
    })
}

fn hashes(out: &Path, inputs: &Inputs) -> io::Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    hashes.insert("inputs".into(), digest(&serde_json::to_vec(inputs)?));
    for (name, path) in [
        ("criteria", &inputs.criteria),
        ("observations", &inputs.observations),
        ("manifest", &inputs.manifest),
    ]
    .into_iter()
    .chain(
        inputs
            .expected_cases
            .as_ref()
            .map(|p| ("expected_cases", p)),
    ) {
        let bytes = read_file(&inputs.checkout.join(path))
            .ok_or_else(|| io::Error::other(format!("missing or unreadable {name}")))?;
        hashes.insert(name.into(), digest(&bytes));
    }
    if let Some(path) = &inputs.runner_result {
        let bytes = read_file(&inputs.checkout.join(path))
            .ok_or_else(|| io::Error::other("missing or unreadable runner result"))?;
        if read_file(&out.join("runner-result.json")).as_deref() != Some(&bytes) {
            return Err(io::Error::other("missing or changed runner-result.json"));
        }
        hashes.insert("runner_result".into(), digest(&bytes));
    }
    for stage in ["context", "tests", "evidence"] {
        for ext in ["json", "stderr", "exit"] {
            let name = format!("{stage}.{ext}");
            hashes.insert(name.clone(), digest(&read(&out.join(name))?));
        }
    }
    Ok(hashes)
}

fn create(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

fn checkout_change(saved: &[u8], fresh: &[u8]) -> String {
    let old: Value = serde_json::from_slice(saved).unwrap_or_default();
    let new: Value = serde_json::from_slice(fresh).unwrap_or_default();
    for key in [
        "revision",
        "head",
        "branch",
        "worktree",
        "staged",
        "unstaged",
        "untracked",
        "conflicted",
        "upstream",
        "instructions",
        "root",
        "kind",
        "tools",
    ] {
        if old["data"][key] != new["data"][key] {
            return format!("checkout {key} changed, inspect context.json");
        }
    }
    "checkout inspection changed, inspect context.json".into()
}

// Only diagnose after strict replay has failed. Never log file contents or absolute paths.
fn manifest_change(inputs: &Inputs) -> Option<String> {
    let manifest: Value =
        serde_json::from_slice(&read_file(&inputs.checkout.join(&inputs.manifest))?).ok()?;
    for (key, kind) in [("inputs", "tested input"), ("reports", "report")] {
        let mut budget = 128usize << 20;
        for item in manifest[key].as_array().into_iter().flatten().take(512) {
            let name = item["path"].as_str()?;
            let path = Path::new(name);
            if path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return None;
            }
            let file = inputs.checkout.join(path);
            if key == "reports"
                && file.extension().is_some_and(|ext| ext == "xcresult")
                && file.is_dir()
            {
                continue;
            }
            let problem = if let Some(bytes) = read_file(&file) {
                budget = budget.checked_sub(bytes.len())?;
                if digest(&bytes).eq_ignore_ascii_case(item["sha256"].as_str()?) {
                    continue;
                }
                "changed"
            } else {
                "missing or unreadable"
            };
            let label: String = name.escape_debug().take(160).collect();
            return Some(format!("{problem} {kind} '{label}'"));
        }
    }
    None
}

fn stage(mut command: Command, out: &Path, name: &str, replay: Option<&Inputs>) -> io::Result<u8> {
    let record_path = out.join(format!("{name}.json"));
    if let Some(inputs) = replay {
        let fresh = command.output()?;
        let saved = read(&record_path)?;
        if !fresh.status.success()
            || fresh.stdout != saved
            || read(&out.join(format!("{name}.exit")))? != b"0\n"
        {
            let reason = match name {
                "context" => checkout_change(&saved, &fresh.stdout),
                "tests" => manifest_change(inputs).unwrap_or_else(|| {
                    "report set or test results changed, check the original manifest".into()
                }),
                _ => "decision changed, check original criteria and observations".into(),
            };
            return Err(io::Error::other(reason));
        }
        return Ok(0);
    }
    let stdout = create(&record_path)?;
    let stderr = create(&out.join(format!("{name}.stderr")))?;
    let mut exit = create(&out.join(format!("{name}.exit")))?;
    let code = match command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr.try_clone()?)
        .status()
    {
        Ok(s) => s.code().unwrap_or(-1),
        Err(e) => {
            writeln!(&stderr, "{}: {e}", command.get_program().to_string_lossy())?;
            -1
        }
    };
    writeln!(exit, "{code}")?;
    let record = fs::read(record_path)?;
    let value: Value = serde_json::from_slice(&record).unwrap_or_default();
    if !(0..=3).contains(&code) || value["status"] != STATES[code as usize] {
        return Ok(2);
    }
    Ok(code as u8)
}

#[derive(Default)]
struct Options {
    expected_cases: Option<String>,
    runner_result: Option<String>,
    require_runner: bool,
    require_job: bool,
}

fn check(out: &Path, args: &[String], opts: Options) -> io::Result<u8> {
    let bin = env::current_exe()?.canonicalize()?;
    let bin = bin.parent().unwrap();
    let verify = args.is_empty();
    let invalid = || io::Error::other(USAGE);
    let absolute = env::current_dir()?.join(out);
    let parent = absolute.parent().ok_or_else(invalid)?.canonicalize()?;
    let dir = parent.join(absolute.file_name().ok_or_else(invalid)?);
    let out = dir.as_path();
    let handoff_path = out.join("handoff.json");
    let (inputs, expected) = if verify {
        let saved: Handoff = serde_json::from_slice(&read(&handoff_path)?)?;
        (saved.inputs, Some(saved.sha256))
    } else {
        (
            Inputs {
                checkout: env::current_dir()?.canonicalize()?,
                criteria: args[0].clone(),
                observations: args[1].clone(),
                manifest: args[2].clone(),
                reports: args[3..].to_vec(),
                expected_cases: opts.expected_cases,
                runner_result: opts.runner_result,
            },
            None,
        )
    };
    if (opts.require_runner || opts.require_job) && inputs.runner_result.is_none() {
        return Err(io::Error::other("a bound runner result is required"));
    }
    let root = &inputs.checkout;
    if !root.is_absolute() || !root.join(".git").exists() {
        if verify {
            return Err(io::Error::other("original checkout missing or invalid"));
        }
        return Err(io::Error::other(format!(
            "wrong checkout: run at the original Git checkout root, missing .git in {root:?}"
        )));
    }
    if parent
        .ancestors()
        .any(|a| fs::canonicalize(a).is_ok_and(|p| p == *root))
    {
        return Err(io::Error::other(
            "choose a fresh output directory outside the checkout",
        ));
    }
    if let Some(expected) = expected {
        if inputs.reports.is_empty()
            || inputs.reports.len() + usize::from(inputs.expected_cases.is_some()) > 63
            || [&inputs.criteria, &inputs.observations, &inputs.manifest]
                .into_iter()
                .chain(&inputs.expected_cases)
                .chain(&inputs.runner_result)
                .chain(&inputs.reports)
                .any(|v| v.is_empty() || v.starts_with('-') || v.len() > 4096)
        {
            return Err(io::Error::other("invalid handoff inputs"));
        }
        let current = hashes(out, &inputs)?;
        if current != expected {
            let key = current
                .iter()
                .find(|(k, v)| expected.get(*k) != Some(*v))
                .map_or("handoff", |(k, _)| k.as_str());
            return Err(io::Error::other(format!(
                "{key} changed; preserve originals and collect fresh evidence"
            )));
        }
    } else {
        DirBuilder::new().mode(0o700).create(out).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::other(format!(
                    "output already exists: {out:?}; choose a fresh directory or use --verify OUT"
                ))
            } else {
                e
            }
        })?;
    }
    let runner = inputs
        .runner_result
        .as_ref()
        .map(|p| runner_result(&root.join(p), out, verify, opts.require_job))
        .transpose()?;
    let run = |name: &str, tool: &str, args: &[&str]| {
        let mut command = Command::new(bin.join(tool));
        command.current_dir(root).args(args);
        stage(command, out, name, verify.then_some(&inputs))
    };
    let context_file = out.join("context.json");
    let tests_file = out.join("tests.json");
    let evidence_args = [
        "--brief",
        "--context",
        context_file.to_str().ok_or_else(invalid)?,
        "--tests",
        tests_file.to_str().ok_or_else(invalid)?,
        "--requirements",
        &inputs.criteria,
        "--observations",
        &inputs.observations,
    ];
    let mut tests_args = vec!["--run-manifest", inputs.manifest.as_str()];
    if let Some(cases) = &inputs.expected_cases {
        tests_args.extend(["--expected-cases", cases]);
    }
    for report in &inputs.reports {
        if !verify && !root.join(report).exists() {
            eprintln!(
                "agent-check: missing report input {report:?}; check paths relative to {root:?}"
            );
        }
        tests_args.extend(["--input", report]);
    }
    let (context, tests) = std::thread::scope(|s| {
        let c = s.spawn(|| run("context", "agent-context", &["--path", "."]));
        let t = run("tests", "agent-test-results", &tests_args);
        (c.join().unwrap(), t)
    });
    let tests = tests?;
    let context = context?;
    if tests == 3 {
        eprintln!(
            "agent-check: check reports, tested inputs and case coverage at {root:?}; see tests.json warnings"
        );
    }
    let evidence = run("evidence", "agent-evidence", &evidence_args)?;
    let mut result = [2, 1, 3]
        .into_iter()
        .find(|c| [context, tests, evidence].contains(c))
        .unwrap_or(0);
    if result == 0 {
        // A waived test criterion can pass without checking the run identity.
        let criteria: Value = serde_json::from_slice(&read(&root.join(&inputs.criteria))?)?;
        let results: Value = serde_json::from_slice(&read(&tests_file)?)?;
        let provenance = &results["data"]["provenance"];
        let checkout: Value = serde_json::from_slice(&read(&context_file)?)?;
        if checkout["data"]["revision"] != criteria["revision"]
            || runner
                .as_ref()
                .is_some_and(|r| criteria["run_id"] != r.run_id)
            || provenance["matched"] != true
            || ["revision", "run_id", "task"]
                .iter()
                .any(|key| provenance[key] != criteria[key])
        {
            return Err(io::Error::other(
                "checkout or run provenance does not match criteria",
            ));
        }
    }
    if let Some(r) = &runner {
        if r.exit != 0 || r.expected_exit != 0 || !r.timeout.is_null() {
            eprintln!(
                "agent-check: runner exit={} expected_exit={} timed_out={}",
                r.exit,
                r.expected_exit,
                !r.timeout.is_null()
            );
            if result != 2 {
                result = 1;
            }
        }
    } else if result == 0 {
        eprintln!("agent-check: runner result unbound, verify the original exit manually");
    }
    if result == 0 && !verify {
        let handoff = Handoff {
            sha256: hashes(out, &inputs)?,
            inputs,
        };
        serde_json::to_writer_pretty(create(&handoff_path)?, &handoff)?;
    }
    if result != 0 {
        eprintln!("agent-check: context={context} tests={tests} evidence={evidence} in {out:?}");
    }
    if result == evidence && result != 2 {
        print!("{}", fs::read_to_string(out.join("evidence.json"))?);
    } else {
        let mut summary = json!({"status":STATES[result as usize],"context":context,"tests":tests,"evidence":evidence});
        if let Some(r) = runner {
            summary["runner"] = json!({"exit":r.exit, "expected_exit":r.expected_exit, "timed_out":!r.timeout.is_null()});
        }
        println!("{summary}");
    }
    Ok(result)
}
fn main() {
    let mut args: Vec<_> = env::args_os()
        .skip(1)
        .map(|a| a.into_string().unwrap_or_default())
        .collect();
    if args == ["--version"] {
        println!("agent-check {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args == ["--help"] {
        println!("{USAGE}");
        return;
    }
    let valid = |v: &String| !v.is_empty() && !v.starts_with('-') && v.len() <= 4096;
    let mut opts = Options::default();
    if let [verify, _, flag] = args.as_slice()
        && verify == "--verify"
        && matches!(flag.as_str(), "--require-runner" | "--require-job")
    {
        args.rotate_right(1);
    }
    let mut args = args.as_slice();
    loop {
        match args {
            [flag, rest @ ..] if flag == "--require-runner" && !opts.require_runner => {
                opts.require_runner = true;
                args = rest;
            }
            [flag, rest @ ..] if flag == "--require-job" && !opts.require_job => {
                opts.require_job = true;
                args = rest;
            }
            [flag, file, rest @ ..] if valid(file) => {
                match flag.as_str() {
                    "--expected-cases" if opts.expected_cases.is_none() => {
                        opts.expected_cases = Some(file.clone())
                    }
                    "--runner-result" if opts.runner_result.is_none() => {
                        opts.runner_result = Some(file.clone())
                    }
                    _ => break,
                }
                args = rest;
            }
            _ => break,
        }
    }
    let result = match args {
        [flag, out]
            if opts.expected_cases.is_none()
                && opts.runner_result.is_none()
                && flag == "--verify"
                && valid(out) =>
        {
            check(Path::new(out), &[], opts)
        }
        [out, rest @ ..] if rest.len() >= 4 && args.iter().all(valid) => {
            check(Path::new(out), rest, opts)
        }
        [_, _, _, _] if args.iter().all(valid) => Err(io::Error::other(
            "missing reports; append at least one report file or task directory after MANIFEST",
        )),
        _ => Err(io::Error::other(USAGE)),
    };
    std::process::exit(result.unwrap_or_else(|e| {
        eprintln!("agent-check: {e}");
        2
    }) as i32)
}
