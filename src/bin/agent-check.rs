use agent_tools::read_file;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const STATES: [&str; 4] = ["pass", "fail", "invalid", "incomplete"];
const USAGE: &str =
    "agent-check [--expected-cases FILE] OUT CRITERIA OBSERVATIONS MANIFEST REPORT...
Run at the checkout root. Use a fresh directory outside it.
Use --expected-cases for exact JUnit coverage. Include inputs in MANIFEST to bind tested files.
agent-check --verify OUT
Recheck a trusted, successful handoff from any directory without changing OUT.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    checkout: PathBuf,
    criteria: String,
    observations: String,
    manifest: String,
    reports: Vec<String>,
    // Keep the serialized inputs digest identical for pre-inventory handoffs.
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_cases: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    inputs: Inputs,
    sha256: BTreeMap<String, String>,
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_file(path)
        .ok_or_else(|| io::Error::other(format!("missing, unsafe or unreadable file: {path:?}")))
}

fn hashes(out: &Path, inputs: &Inputs) -> io::Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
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
        hashes.insert(name.into(), digest(&read(&inputs.checkout.join(path))?));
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

fn stage(mut command: Command, out: &Path, name: &str, verify: bool) -> io::Result<u8> {
    let record_path = out.join(format!("{name}.json"));
    if verify {
        let fresh = command.output()?;
        if !fresh.status.success()
            || fresh.stdout != read(&record_path)?
            || read(&out.join(format!("{name}.exit")))? != b"0\n"
        {
            let reason = match name {
                "context" => "original checkout or revision changed, inspect context.json",
                "tests" => {
                    "missing or changed reports or tested inputs, check the original manifest"
                }
                _ => "decision changed, check original criteria and observations",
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

fn check(out: &Path, args: &[String], expected_cases: Option<&str>) -> io::Result<u8> {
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
                expected_cases: expected_cases.map(str::to_owned),
            },
            None,
        )
    };
    let root = &inputs.checkout;
    if !root.is_absolute() || !root.join(".git").exists() {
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
    let run = |name: &str, tool: &str, args: &[&str]| {
        let mut command = Command::new(bin.join(tool));
        command.current_dir(root).args(args);
        stage(command, out, name, verify)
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
        if !root.join(report).exists() {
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
    let result = [2, 1, 3]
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
        println!(
            "{}",
            json!({"status":STATES[result as usize],"context":context,"tests":tests,"evidence":evidence})
        );
    }
    Ok(result)
}
fn main() {
    let args: Vec<_> = env::args_os()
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
    let valid = |v: &String| !v.is_empty() && !v.starts_with('-');
    let (inventory, args) = match args.as_slice() {
        [flag, file, rest @ ..] if flag == "--expected-cases" && valid(file) => {
            (Some(file.as_str()), rest)
        }
        args => (None, args),
    };
    let result = match args {
        [flag, out] if inventory.is_none() && flag == "--verify" && valid(out) => {
            check(Path::new(out), &[], None)
        }
        [out, rest @ ..] if rest.len() >= 4 && args.iter().all(valid) => {
            check(Path::new(out), rest, inventory)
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
