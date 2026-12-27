use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::{Component, Path},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

static BRIEF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn brief() -> bool {
    BRIEF.get().copied().unwrap_or(false)
}

pub fn args(tool: &str, help: &str, allowed: &[&str]) -> Vec<(String, String)> {
    let mut a: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().unwrap_or_default())
        .collect();
    let mut diagnostics = false;
    if a.iter().any(|s| s == "--brief") {
        set_brief();
    }
    let mut seen_brief = false;
    while let Some(i) = a.iter().position(|s| {
        s == "--brief" || (s == "--diagnostics" && allowed.contains(&"--diagnostics"))
    }) {
        let seen = if a.remove(i) == "--brief" {
            &mut seen_brief
        } else {
            &mut diagnostics
        };
        if i % 2 != 0 || *seen {
            invalid(tool)
        }
        *seen = true;
    }
    if diagnostics && a.len() < 2 {
        invalid(tool)
    }
    if a == ["--help"] {
        println!(
            "{help}\n--brief  Short JSON for reading. Omit for full v1 records and evidence inputs.\nExit 0 complete, 1 negative, 2 invalid, 3 incomplete."
        );
        std::process::exit(0)
    }
    if a == ["--version"] {
        println!("{tool} {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0)
    }
    if a.len() > 128 && allowed.contains(&"--input") {
        let inputs = a.chunks(2).filter(|p| p[0] == "--input").count();
        let rejected = if a[128] == "--input" {
            let index = a[..128].chunks(2).filter(|p| p[0] == "--input").count() + 1;
            format!("--input {index} of {inputs}")
        } else {
            format!("option 65 ({inputs} inputs)")
        };
        emit(
            tool,
            2,
            json!({}),
            vec![format!(
                "{rejected} exceeds 64 option/value pairs including --run-manifest and --limit. Pass task directories instead of individual XML files (512 reports maximum)."
            )],
            json!([]),
        )
    }
    if a.len() > 128
        || a.chunks(2).any(|p| {
            p.len() != 2
                || !allowed.contains(&p[0].as_str())
                || p[1].is_empty()
                || p[1].starts_with("--")
                || p[1].len() > 4096
        })
    {
        invalid(tool)
    }
    let mut pairs: Vec<_> = a.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect();
    if diagnostics {
        pairs.push(("--diagnostics".into(), String::new()));
    }
    pairs
}
pub fn invalid(tool: &str) -> ! {
    emit(
        tool,
        2,
        json!({}),
        vec!["Invalid input. See --help.".into()],
        json!([]),
    )
}
#[derive(serde::Serialize)]
struct Report<'a, S> {
    data: Value,
    schema_version: u8,
    sources: S,
    status: &'a str,
    tool: &'a str,
    warnings: Vec<String>,
}

pub fn emit(
    tool: &str,
    code: u8,
    mut data: Value,
    warnings: Vec<String>,
    sources: impl serde::Serialize,
) -> ! {
    let status = ["pass", "fail", "invalid", "incomplete"][code as usize];
    let out = if brief() {
        data["status"] = json!(status);
        if !warnings.is_empty() {
            data["warnings"] = json!(warnings)
        }
        data.to_string()
    } else {
        serde_json::to_string(&Report {
            data,
            schema_version: 1,
            sources,
            status,
            tool,
            warnings,
        })
        .unwrap()
    };
    if out.len() > 4 * 1024 * 1024 {
        invalid(tool)
    }
    if code != 0 && !brief() {
        eprintln!("{tool}: {status}. See JSON details and --help.")
    }
    println!("{out}");
    std::process::exit(code.into())
}
pub fn safe_path(path: &Path) -> bool {
    let mut p = std::path::PathBuf::new();
    for c in path.components() {
        if c == Component::ParentDir {
            return false;
        }
        p.push(c);
        if p.is_symlink() {
            return false;
        }
    }
    true
}
pub fn read_file(path: &Path) -> Option<Vec<u8>> {
    if !safe_path(path) {
        return None;
    }
    let meta = path.metadata().ok()?;
    let size = meta.len();
    if !meta.is_file() || size > 16777216 {
        return None;
    }
    let mut buf = Vec::with_capacity(size as usize + 1);
    std::fs::File::open(path)
        .ok()?
        .take(16777217)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= 16777216).then_some(buf)
}
pub fn capture(cmd: &mut Command) -> Option<Vec<u8>> {
    capture_with_timeout(cmd, Duration::from_secs(15))
}

pub fn capture_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take()?;
    let deadline = Instant::now() + timeout;
    let (writer, reader) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        if pipe.take(16777217).read_to_end(&mut b).is_ok() && b.len() <= 16777216 {
            let _ = writer.send(b);
        }
    });
    match child.wait_timeout(timeout) {
        Ok(Some(s)) if s.success() => reader
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok(),
        Ok(Some(_)) => None,
        _ => {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            None
        }
    }
}

pub fn set_brief() {
    let _ = BRIEF.set(true);
}
