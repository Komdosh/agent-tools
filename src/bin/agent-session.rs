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
The Markdown view is DIR/tasks/execution.md. Keep the original release for resume.";

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!("agent-session {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args == ["--help"] {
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
    for name in ["agent-lock", "agent-plan"] {
        let file = native.join(name);
        let meta = file.symlink_metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.mode() & 0o6022 != 0
            || fs::read(&file)? != fs::read(exe.with_file_name(name))?
        {
            return Err(io::Error::other("Pin mismatch. Check the original release"));
        }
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
