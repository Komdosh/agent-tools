use std::{
    env,
    fs::{self, DirBuilder},
    io,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    },
    path::Path,
    process::Command,
};

const HELP: &str = "agent-session DIR init | COMMAND ...
Pin a new task in a private directory. Use agent-plan commands with shell-quoted batch lines.
add ID RESULT CHECK WEIGHT [DEPENDENCY ...]    WEIGHT 1..100
Pass dependencies separately, e.g. add Ship Release Approved 1 QA REV
priority ID P0..P9 | after ID [DEPENDENCY ...]
start ID OWNER | verify ID TOKEN EVIDENCE
block ID REASON | reopen ID REASON | retire ID REASON
start-final TESTER CANDIDATE STAGE | finish PASS FILE | show | check | batch
New sessions require an assigned tester's whole-task JSON verdict (up to 1 MiB).
The Markdown view is DIR/tasks/execution.md. Keep the original release for resume.";

// Keep the task's pinned executables. Never mix helpers from two releases.
fn previous_release(dir: &Path, matches: impl Fn(&Path) -> bool) -> bool {
    let Some(parent) = dir.parent() else {
        return false;
    };
    let version = |path: &Path| {
        let mut parts = path.file_name()?.to_str()?.strip_prefix('v')?.split('.');
        let numbers = [
            parts.next()?.parse::<u64>().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        ];
        parts.next().is_none().then_some(numbers)
    };
    let Some(current) = version(dir) else {
        return false;
    };
    if !parent.ends_with("releases") || !dir.ends_with(concat!("v", env!("CARGO_PKG_VERSION"))) {
        return false;
    }
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let trusted = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o022 == 0)
    };
    trusted(parent)
        && parent.read_dir().is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                let path = entry.path();
                version(&path).is_some_and(|v| v < current)
                    && trusted(&path)
                    && path.join("agent-session").is_file()
                    && matches(&path)
            })
        })
}

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!("agent-session {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if (1..=3).contains(&args.len()) && args.last().is_some_and(|a| a == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let [dir, op, rest @ ..] = args.as_slice() else {
        return Err(io::Error::other(HELP));
    };
    let root = Path::new(dir);
    let meta = root.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("Expected an owner-only task directory"));
    }
    let root = root.canonicalize()?;
    let tasks = root.join("tasks");
    let native = root.join("native");
    let store = root.join("plan-lock");
    let exe = env::current_exe()?.canonicalize()?;
    if tasks.is_symlink() || native.is_symlink() || store.is_symlink() {
        return Err(io::Error::other("Unsafe task path"));
    }
    if op == "init" && rest.is_empty() {
        if !tasks.exists() {
            DirBuilder::new().mode(0o700).create(&tasks)?;
        }
        if tasks.read_dir()?.next().is_some() || store.exists() {
            return Err(io::Error::other(
                "Resume existing work with its original tools",
            ));
        }
        return Err(Command::new(exe.with_file_name("agent-pin"))
            .arg(native)
            .exec());
    }
    if !tasks.is_dir() || tasks.join("execution.owners.json").try_exists()? {
        return Err(io::Error::other(
            "Use a fresh session or resume with its original tools",
        ));
    }
    let read_pin = |name: &str| {
        let file = native.join(name);
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o6022 != 0 {
            return Err(io::Error::other("Unsafe pin"));
        }
        fs::read(file)
    };
    let lock = read_pin("agent-lock")?;
    let plan = read_pin("agent-plan")?;
    let matches = |dir: &Path| {
        [("agent-lock", &lock), ("agent-plan", &plan)]
            .iter()
            .all(|(name, bytes)| {
                let path = dir.join(name);
                path.symlink_metadata().is_ok_and(|m| {
                    m.is_file() && m.mode() & 0o6022 == 0 && m.len() == bytes.len() as u64
                }) && fs::read(path).is_ok_and(|data| data == **bytes)
            })
    };
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing executable directory"))?;
    if !matches(dir) && !previous_release(dir, matches) {
        return Err(io::Error::other("Pin mismatch. Check the original release"));
    }
    Err(Command::new(native.join("agent-lock"))
        .arg("--store")
        .arg(store)
        .arg("--owner")
        .arg(format!("session-{}", std::process::id()))
        .args(["run", "--wait", "30", "execution", "--"])
        .arg(native.join("agent-plan"))
        .arg("--markdown")
        .arg(tasks.join("execution.plan"))
        .args(&args[1..])
        .exec())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("agent-session: {e}");
        std::process::exit(2)
    }
}
