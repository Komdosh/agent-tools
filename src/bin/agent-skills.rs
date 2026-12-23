use agent_tools::{capture, emit, invalid, set_brief};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const TOOL: &str = "agent-skills";
const HELP: &str = "agent-skills status --active DIR --base DIR
agent-skills update --active DIR --base DIR --upstream DIR --backup NEW_DIR [--check]
agent-skills restore|recover --active DIR --backup DIR
Compare, merge or roll back one skill offline. Use separate directories and a fresh backup on the same filesystem.
Each input must contain SKILL.md. Regular files only, 16 MiB per tree, 4096 entries.
--brief  Short JSON. Exit 0 success, 1 drift or conflict, 2 invalid input or I/O error.";

type Entry = (u32, Vec<u8>);
type Tree = BTreeMap<PathBuf, Entry>;

fn ensure(ok: bool, message: &str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(message.to_owned()))
    }
}

fn read_tree(root: &Path) -> io::Result<Tree> {
    let mut files = Tree::new();
    let mut dirs = vec![PathBuf::new()];
    let mut remaining = 16 * 1024 * 1024;
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(root.join(&dir))? {
            count += 1;
            let item = item?;
            let name = dir.join(item.file_name());
            ensure(
                count <= 4096 && name.to_str().is_some(),
                "Too many entries or non-UTF-8 path",
            )?;
            let kind = item.file_type()?;
            if kind.is_dir() {
                dirs.push(name);
                continue;
            }
            ensure(
                kind.is_file(),
                "Only regular files and directories are supported",
            )?;
            let meta = item.metadata()?;
            ensure(meta.len() <= remaining, "Skill exceeds 16 MiB")?;
            let bytes = fs::read(item.path())?;
            ensure(bytes.len() as u64 == meta.len(), "File changed during read")?;
            remaining -= meta.len();
            files.insert(name, (meta.permissions().mode() & 0o777, bytes));
        }
    }
    ensure(
        files.contains_key(Path::new("SKILL.md")),
        "Missing SKILL.md",
    )?;
    Ok(files)
}

fn digest(files: &Tree) -> String {
    let mut hash = Sha256::new();
    for (name, (mode, content)) in files {
        hash.update(name.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(mode.to_le_bytes());
        hash.update((content.len() as u64).to_le_bytes());
        hash.update(content);
    }
    format!("{:x}", hash.finalize())
}

fn choose<T: Eq>(local: T, base: T, new: T) -> Option<T> {
    if local == base {
        Some(new)
    } else if new == base || local == new {
        Some(local)
    } else {
        None
    }
}

fn merge(name: &Path, trees: [&Tree; 3], roots: [&Path; 3]) -> Option<Option<Entry>> {
    let [active, base, upstream] = trees.map(|t| t.get(name));
    if let Some(value) = choose(active, base, upstream) {
        return Some(value.cloned());
    }
    let (a, b, u) = (active?, base?, upstream?);
    let mode = choose(a.0, b.0, u.0)?;
    let content = match choose(&a.1, &b.1, &u.1) {
        Some(data) => data.clone(),
        None => capture(
            Command::new("git")
                .args(["merge-file", "-p", "--"])
                .args(roots.map(|r| r.join(name))),
        )?,
    };
    Some(Some((mode, content)))
}

fn swap(active: &Path, from: &Path, save: &Path) -> io::Result<()> {
    ensure(
        !save.try_exists()? && !save.is_symlink(),
        "Backup already used",
    )?;
    fs::rename(active, save)?;
    if let Err(error) = fs::rename(from, active) {
        fs::rename(save, active)
            .map_err(|_| io::Error::other("Interrupted swap. Inspect backup and run recover"))?;
        return Err(error);
    }
    Ok(())
}

fn run(action: &str, paths: &BTreeMap<String, PathBuf>, check: bool) -> io::Result<(u8, Value)> {
    let active = &paths["--active"];
    let parent = File::open(active.parent().unwrap())?;
    parent.try_lock()?;
    let backup = paths.get("--backup");
    if matches!(action, "restore" | "recover") {
        let backup = backup.unwrap();
        let before = backup.join("before");
        let manifest = backup.join("snapshot.json");
        ensure(
            before.symlink_metadata()?.is_dir()
                && manifest.symlink_metadata()?.is_file()
                && manifest.metadata()?.len() <= 65536,
            "Invalid backup",
        )?;
        let record: Value = serde_json::from_slice(&fs::read(manifest)?)?;
        ensure(
            record == json!({"active":active,"sha256":digest(&read_tree(&before)?)}),
            "Wrong or damaged backup",
        )?;
        if action == "recover" {
            ensure(
                !active.try_exists()?,
                "Active directory exists. Inspect it before using restore",
            )?;
            fs::rename(before, active)?;
        } else {
            ensure(active.is_dir(), "Missing active directory. Use recover")?;
            swap(active, &before, &backup.join("displaced"))?;
        }
        return Ok((0, json!({"action":action,"backup":backup})));
    }
    let base = &paths["--base"];
    let a = read_tree(active)?;
    let b = read_tree(base)?;
    if action == "status" {
        return Ok((
            u8::from(a != b),
            json!({"action":action,"modified":a!=b,"files":a.len()}),
        ));
    }
    let backup = backup.unwrap();
    ensure(!backup.try_exists()?, "Backup must be a new directory")?;
    let upstream = &paths["--upstream"];
    let u = read_tree(upstream)?;
    let mut merged = Tree::new();
    for name in a
        .keys()
        .chain(b.keys())
        .chain(u.keys())
        .collect::<BTreeSet<_>>()
    {
        match merge(name, [&a, &b, &u], [active, base, upstream]) {
            Some(Some(entry)) if !name.ancestors().skip(1).any(|p| merged.contains_key(p)) => {
                merged.insert(name.clone(), entry);
            }
            Some(None) => (),
            _ => return Ok((1, json!({"action":action,"conflict":name,"changed":false}))),
        }
    }
    let changed = merged != a;
    ensure(
        merged.values().map(|(_, data)| data.len()).sum::<usize>() <= 16 * 1024 * 1024,
        "Merged tree exceeds 16 MiB",
    )?;
    if changed && !check {
        fs::DirBuilder::new().mode(0o700).create(backup)?;
        let stage = backup.join("stage");
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        for (name, (mode, data)) in &merged {
            let path = stage.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            let mut file = File::create_new(path)?;
            file.write_all(data)?;
            file.set_permissions(fs::Permissions::from_mode(*mode))?;
        }
        ensure(
            read_tree(&stage)? == merged && read_tree(active)? == a,
            "Staged or active skill changed",
        )?;
        fs::write(
            backup.join("snapshot.json"),
            json!({"active":active,"sha256":digest(&a)}).to_string(),
        )?;
        swap(active, &stage, &backup.join("before"))?;
    }
    Ok((
        0,
        json!({"action":action,"check":check,"changed":changed&&!check,"would_change":changed,"backup":backup}),
    ))
}

fn main() {
    let mut args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().unwrap_or_else(|_| invalid(TOOL)))
        .collect();
    if args == ["--help"] {
        println!("{HELP}");
        return;
    }
    if args == ["--version"] {
        println!("{TOOL} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--brief") {
        args.remove(i);
        set_brief();
    }
    let Some((action, options)) = args.split_first() else {
        invalid(TOOL)
    };
    let keys: &[&str] = match action.as_str() {
        "status" => &["--active", "--base"],
        "update" => &["--active", "--base", "--upstream", "--backup"],
        "restore" | "recover" => &["--active", "--backup"],
        _ => invalid(TOOL),
    };
    let mut paths: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut identities = BTreeSet::new();
    let mut check = false;
    let mut iter = options.iter();
    while let Some(key) = iter.next() {
        if key == "--check" && action == "update" && !check {
            check = true;
            continue;
        }
        let raw = iter.next().unwrap_or_else(|| invalid(TOOL));
        let p = Path::new(raw);
        if !keys.contains(&key.as_str()) || raw.starts_with("--") || p.file_name().is_none() {
            invalid(TOOL)
        }
        let root = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .unwrap_or_else(|_| invalid(TOOL))
            .join(p.file_name().unwrap());
        let root = match root.symlink_metadata() {
            Ok(meta) if meta.is_dir() && identities.insert((meta.dev(), meta.ino())) => {
                root.canonicalize().unwrap_or_else(|_| invalid(TOOL))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => root,
            _ => invalid(TOOL),
        };
        if root.to_str().is_none() || paths.insert(key.clone(), root).is_some() {
            invalid(TOOL)
        }
    }
    if paths.len() != keys.len() {
        invalid(TOOL)
    }
    for root in paths.values() {
        for parent in root.ancestors().skip(1) {
            let meta = parent.metadata().unwrap_or_else(|_| invalid(TOOL));
            if identities.contains(&(meta.dev(), meta.ino())) {
                invalid(TOOL)
            }
        }
    }
    match run(action, &paths, check) {
        Ok((code, data)) => emit(TOOL, code, data, vec![], json!([paths])),
        Err(err) => emit(TOOL, 2, json!({}), vec![err.to_string()], json!([paths])),
    }
}
