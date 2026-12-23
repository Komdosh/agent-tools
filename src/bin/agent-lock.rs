use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::env;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::{
    fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    process::ExitStatusExt,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const HELP: &str = "agent-lock --store DIR status|queue
agent-lock --store DIR --owner ID claim|release KEY...
agent-lock --store DIR --owner ID run KEY... -- COMMAND [ARG...]
Add --wait SECONDS for claim or run. Use a distinct owner per session. Claims never expire.";
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    owner: String,
    keys: BTreeSet<String>,
    pid: u32,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    held: Vec<Request>,
    queue: Vec<Request>,
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

fn available(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn save(store: &Path, state: &Registry) -> io::Result<()> {
    let path = store.join(format!(".next-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(&serde_json::to_vec(state)?)?;
    file.sync_all()?;
    fs::rename(path, store.join("registry.json"))
}

fn load(store: &Path) -> io::Result<Registry> {
    let path = store.join("registry.json");
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Registry::default()),
        Ok(meta) if meta.is_file() => (),
        _ => return Err(io::Error::other("invalid registry")),
    }
    let mut state: Registry = serde_json::from_slice(&fs::read(path)?)?;
    let mut live = Vec::new();
    for request in state.queue {
        let path = store.join(format!(".wait-{}", request.pid));
        if !path.try_exists()? {
            continue;
        }
        if available(&open(&path)?)? {
            fs::remove_file(path)?;
        } else {
            live.push(request);
        }
    }
    state.queue = live;
    Ok(state)
}

fn release(state: &mut Registry, req: &Request) -> io::Result<()> {
    if !req.keys.iter().all(|key| {
        state
            .held
            .iter()
            .any(|r| r.owner == req.owner && r.keys.contains(key))
    }) {
        return Err(io::Error::other("owner does not hold all keys"));
    }
    for r in &mut state.held {
        r.keys.retain(|key| !req.keys.contains(key));
    }
    state.held.retain(|r| !r.keys.is_empty());
    Ok(())
}

fn execute() -> io::Result<i32> {
    let start = Instant::now();
    let mut args = env::args_os().skip(1);
    let standalone = args.len() == 1;
    let mut store = None;
    let mut owner = None;
    let mut wait = None;
    let mut action = None;
    let mut keys = BTreeSet::new();
    let mut child = Vec::new();
    let invalid = || io::Error::other(HELP);
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        let mut next = || args.next().ok_or_else(invalid);
        match arg.as_str() {
            "--help" if standalone => {
                println!("{HELP}");
                return Ok(0);
            }
            "--version" if standalone => {
                println!("agent-lock {}", env!("CARGO_PKG_VERSION"));
                return Ok(0);
            }
            "--store" if store.is_none() => {
                store = Some(Path::new(&next()?).components().collect::<PathBuf>())
            }
            "--owner" if owner.is_none() => {
                owner = Some(next()?.into_string().map_err(|_| invalid())?)
            }
            "--wait" if wait.is_none() => {
                wait = Some(Duration::from_secs(
                    next()?
                        .to_str()
                        .and_then(|v| v.parse::<u32>().ok())
                        .ok_or_else(invalid)? as u64,
                ))
            }
            "--" => {
                child = args.collect();
                if child.is_empty() {
                    return Err(invalid());
                }
                break;
            }
            s if s.starts_with('-') || s.trim().is_empty() => return Err(invalid()),
            _ if action.is_none() => action = Some(arg),
            _ => {
                keys.insert(arg);
            }
        }
    }
    let store = store
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(invalid)?;
    let action = action.as_deref().ok_or_else(invalid)?;
    let owner = owner.unwrap_or_default();
    if !matches!(action, "claim" | "release" | "run" | "status" | "queue")
        || (action == "run") == child.is_empty()
        || wait.is_some() && !matches!(action, "run" | "claim")
        || (matches!(action, "queue" | "status") && (!owner.is_empty() || !keys.is_empty()))
        || (!matches!(action, "queue" | "status") && (owner.trim().is_empty() || keys.is_empty()))
    {
        return Err(invalid());
    }
    let req = Request {
        owner,
        keys,
        pid: std::process::id(),
    };
    match DirBuilder::new().mode(0o700).create(&store) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let meta = store.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("expected private store directory"));
    }
    let gate = open(&store.join("gate"))?;
    let ticket = store.join(format!(".wait-{}", req.pid));
    let mut waiter = None;
    if matches!(action, "release" | "queue" | "status") {
        gate.lock()?;
        let mut state = load(&store)?;
        match action {
            "status" => println!(
                "{}",
                json!({"status":"pass","held":state.held,"queue":state.queue})
            ),
            "queue" => println!("{}", json!({"status":"pass","queue":state.queue})),
            _ => {
                for r in state.held.iter().filter(|r| !r.keys.is_disjoint(&req.keys)) {
                    let path = store.join(format!(".run-{}", r.pid));
                    if path.try_exists()? && !available(&open(&path)?)? {
                        return Err(io::Error::other("command still running"));
                    }
                }
                release(&mut state, &req)?;
                save(&store, &state)?;
                println!("{}", json!({"status":"pass"}));
            }
        }
        return Ok(0);
    }
    let wait = wait.unwrap_or_default();
    let expired = || !wait.is_zero() && start.elapsed() >= wait;
    let busy = || {
        println!("{}", json!({"status":"busy"}));
        Ok(1)
    };
    loop {
        if expired() {
            return busy();
        }
        if !available(&gate)? {
            if wait.is_zero() {
                return busy();
            }
        } else {
            let mut state = load(&store)?;
            if expired() {
                return busy();
            }
            let blocked = state
                .held
                .iter()
                .chain(state.queue.iter().take_while(|r| r.pid != req.pid))
                .any(|r| !r.keys.is_disjoint(&req.keys));
            if !blocked {
                if waiter.is_some() {
                    state.queue.retain(|r| r.pid != req.pid);
                    fs::remove_file(&ticket)?;
                }
                state.held.push(req.clone());
                if action == "run" {
                    let path = store.join(format!(".run-{}", req.pid));
                    let running = open(&path)?;
                    if !available(&running)? {
                        return busy();
                    }
                    save(&store, &state)?;
                    gate.unlock()?;
                    let result = if expired() {
                        None
                    } else {
                        Some(Command::new(&child[0]).args(&child[1..]).spawn())
                    };
                    let result = match result {
                        Some(Ok(mut process)) => Some(Ok(process.wait()?)),
                        Some(Err(e)) => Some(Err(e)),
                        None => None,
                    };
                    gate.lock()?;
                    let mut state = load(&store)?;
                    fs::remove_file(path)?;
                    release(&mut state, &req)?;
                    save(&store, &state)?;
                    let Some(result) = result else { return busy() };
                    let status = result?;
                    return Ok(status
                        .code()
                        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
                }
                save(&store, &state)?;
                break;
            }
            if wait.is_zero() || state.held.iter().any(|r| r.owner == req.owner) {
                return busy();
            }
            if waiter.is_none() {
                let file = open(&ticket)?;
                if !available(&file)? {
                    return busy();
                }
                waiter = Some(file);
                state.queue.push(req.clone());
                save(&store, &state)?;
            }
            gate.unlock()?;
        }
        std::thread::sleep(POLL.min(wait.saturating_sub(start.elapsed())));
    }
    println!("{}", json!({"status":"pass"}));
    Ok(0)
}

fn main() {
    std::process::exit(execute().unwrap_or_else(|e| {
        println!("{}", json!({"status":"invalid","error":e.to_string()}));
        2
    }))
}
