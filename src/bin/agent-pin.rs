use serde_json::json;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

const HELP: &str = "agent-pin TARGET\nSnapshot adjacent agent-lock and agent-plan in a new private directory. Repeat to verify.";
const TOOLS: [&str; 2] = ["agent-lock", "agent-plan"];

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.mode() & 0o100 == 0 || meta.mode() & 0o6022 != 0 {
        return Err(io::Error::other(
            "expected regular executable without special or shared write permissions",
        ));
    }
    fs::read(path)
}

fn pin(target: &Path) -> io::Result<()> {
    let target = &target.components().collect::<std::path::PathBuf>();
    let source = env::current_exe()?.canonicalize()?;
    let files = TOOLS.map(|tool| read(&source.with_file_name(tool)));
    let [lock, plan] = files;
    let pair = [lock?, plan?];
    if target.file_name().is_none() {
        return Err(io::Error::other("expected a directory name"));
    }
    if !target.try_exists()? {
        let stage = target.with_file_name(format!(".agent-pin-{}", std::process::id()));
        if &stage == target {
            return Err(io::Error::other("reserved staging path"));
        }
        DirBuilder::new().mode(0o700).create(&stage)?;
        let result = (|| {
            for (name, data) in TOOLS.into_iter().zip(&pair) {
                let mut file = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o500)
                    .open(stage.join(name))?;
                file.write_all(data)?;
                file.sync_all()?;
            }
            if target.symlink_metadata().is_ok() {
                return Ok(false);
            }
            fs::rename(&stage, target).map(|_| true)
        })();
        if !matches!(result, Ok(true)) {
            fs::remove_dir_all(&stage)?;
            result?;
        }
    }
    let dir = target.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !dir.is_dir() || dir.mode() & 0o077 != 0 || dir.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("expected private target directory"));
    }
    let mut hashes = serde_json::Map::new();
    for (name, data) in TOOLS.into_iter().zip(pair) {
        let path = target.join(name);
        let meta = path.symlink_metadata()?;
        if meta.uid() != dir.uid() || meta.nlink() != 1 || read(&path)? != data {
            return Err(io::Error::other("snapshot mismatch"));
        }
        hashes.insert(name.into(), json!(format!("{:x}", Sha256::digest(data))));
    }
    println!("{}", json!({"status":"pass","sha256":hashes}));
    Ok(())
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match &args[..] {
        [arg] if arg == "--help" => return println!("{HELP}"),
        [arg] if arg == "--version" => return println!("agent-pin {}", env!("CARGO_PKG_VERSION")),
        [arg] if !arg.as_encoded_bytes().starts_with(b"-") => pin(Path::new(arg)),
        _ => Err(io::Error::other(HELP)),
    };
    if let Err(e) = result {
        println!("{}", json!({"status":"invalid","error":e.to_string()}));
        std::process::exit(2);
    }
}
