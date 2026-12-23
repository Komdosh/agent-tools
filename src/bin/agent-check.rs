use serde_json::{Value, json};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
};

const STATES: [&str; 4] = ["pass", "fail", "invalid", "incomplete"];
const USAGE: &str = "agent-check OUT CRITERIA OBSERVATIONS MANIFEST REPORT...\nRun at the checkout root. Use a fresh directory outside it.";

fn stage(bin: &Path, out: &Path, name: &str, tool: &str, args: &[&str]) -> io::Result<u8> {
    let file = |ext: &str| {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(out.join(format!("{name}.{ext}")))
    };
    let stdout = file("json")?;
    let stderr = file("stderr")?;
    let mut exit = file("exit")?;
    use io::Write;
    let code = match Command::new(bin.join(tool))
        .args(args)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr.try_clone()?)
        .status()
    {
        Ok(s) => s.code().unwrap_or(-1),
        Err(e) => {
            writeln!(&stderr, "{tool}: {e}")?;
            -1
        }
    };
    writeln!(exit, "{code}")?;
    let record = fs::read(out.join(format!("{name}.json")))?;
    let value: Value = serde_json::from_slice(&record).unwrap_or_default();
    if !(0..=3).contains(&code) || value["status"] != STATES[code as usize] {
        return Ok(2);
    }
    Ok(code as u8)
}

fn check(args: &[String]) -> io::Result<u8> {
    let bin = env::current_exe()?.canonicalize()?;
    let bin = bin.parent().unwrap();
    let out = Path::new(&args[0]);
    let invalid = || io::Error::other(USAGE);
    let absolute = env::current_dir()?.join(out);
    let parent = absolute.parent().ok_or_else(invalid)?.canonicalize()?;
    let root = env::current_dir()?.canonicalize()?;
    if !root.join(".git").exists()
        || parent
            .ancestors()
            .any(|a| fs::canonicalize(a).is_ok_and(|p| p == root))
    {
        return Err(invalid());
    }
    let dir = parent.join(absolute.file_name().ok_or_else(invalid)?);
    let out = dir.as_path();
    let context_file = out.join("context.json");
    let tests_file = out.join("tests.json");
    let evidence_args = [
        "--brief",
        "--context",
        context_file.to_str().ok_or_else(invalid)?,
        "--tests",
        tests_file.to_str().ok_or_else(invalid)?,
        "--requirements",
        &args[1],
        "--observations",
        &args[2],
    ];
    DirBuilder::new().mode(0o700).create(out)?;
    let mut inputs = vec!["--run-manifest", args[3].as_str()];
    for report in &args[4..] {
        inputs.extend(["--input", report]);
    }
    let (context, tests) = std::thread::scope(|s| {
        let c = s.spawn(|| stage(bin, out, "context", "agent-context", &["--path", "."]));
        let t = stage(bin, out, "tests", "agent-test-results", &inputs);
        (c.join().unwrap(), t)
    });
    let (context, tests) = (context?, tests?);
    let evidence = stage(bin, out, "evidence", "agent-evidence", &evidence_args)?;
    let result = [2, 1, 3]
        .into_iter()
        .find(|c| [context, tests, evidence].contains(c))
        .unwrap_or(0);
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
    if args.len() < 5 || args.iter().any(|v| v.is_empty() || v.starts_with('-')) {
        eprintln!("{USAGE}");
        std::process::exit(2)
    }
    std::process::exit(check(&args).unwrap_or_else(|e| {
        eprintln!("agent-check: {e}");
        2
    }) as i32)
}
