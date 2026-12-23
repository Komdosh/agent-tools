use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::{Component, Path},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

pub fn args(tool: &str, help: &str, allowed: &[&str]) -> Vec<(String, String)> {
    let a: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().unwrap_or_default())
        .collect();
    if a == ["--help"] {
        println!("{help}\nExit 0 complete, 1 negative, 2 invalid, 3 incomplete.");
        std::process::exit(0)
    }
    if a == ["--version"] {
        println!("{tool} {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0)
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
    a.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect()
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
pub fn emit(tool: &str, code: u8, data: Value, warnings: Vec<String>, sources: Value) -> ! {
    let status = ["pass", "fail", "invalid", "incomplete"][code as usize];
    let out=json!({"schema_version":1,"tool":tool,"status":status,"data":data,"warnings":warnings,"sources":sources}).to_string();
    if out.len() > 4 * 1024 * 1024 {
        invalid(tool)
    }
    if code != 0 {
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
    if !safe_path(path) || !path.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(16777217)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= 16777216).then_some(buf)
}
pub fn capture(cmd: &mut Command) -> Option<Vec<u8>> {
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take()?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let (writer, reader) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        if pipe.take(16777217).read_to_end(&mut b).is_ok() && b.len() <= 16777216 {
            let _ = writer.send(b);
        }
    });
    match child.wait_timeout(Duration::from_secs(15)) {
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
