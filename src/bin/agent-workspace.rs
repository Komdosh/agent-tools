use agent_tools::{emit, invalid, safe_path, set_brief};
use serde_json::json;
use std::{
    env,
    path::{Path, PathBuf},
};
const TOOL: &str = "agent-workspace";
const HELP:&str="agent-workspace [NAME] [--cwd DIR] [--root DIR] [--memory | --archive | --denials] [--brief]
Find workflow files from the current directory up to the nearest checkout or explicit ancestor. Prints paths only.";

fn main() {
    let standalone = env::args_os().len() == 2;
    let mut args = env::args_os()
        .skip(1)
        .map(|s| s.into_string().unwrap_or_else(|_| invalid(TOOL)));
    let mut cwd = None;
    let mut root = None;
    let mut mode = None;
    let mut name = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" if standalone => {
                println!("{TOOL} {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" if standalone => {
                println!("{HELP}");
                return;
            }
            "--brief" => set_brief(),
            "--cwd" if cwd.is_none() => cwd = Some(args.next().unwrap_or_else(|| invalid(TOOL))),
            "--root" if root.is_none() => root = Some(args.next().unwrap_or_else(|| invalid(TOOL))),
            "--memory" | "--archive" | "--denials" if mode.is_none() && name.is_none() => {
                mode = Some(a)
            }
            _ if !a.starts_with('-') && name.is_none() && mode.is_none() => {
                let n = a.strip_prefix(['/', '$']).unwrap_or(&a);
                if n.is_empty()
                    || n.len() > 128
                    || n.starts_with('.')
                    || !n
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                {
                    invalid(TOOL)
                }
                name = Some(n.to_owned());
            }
            _ => invalid(TOOL),
        }
    }
    let directory = |s: &str| {
        Path::new(s)
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| invalid(TOOL))
    };
    let cwd = directory(cwd.as_deref().unwrap_or("."));
    let root = root.as_deref().map(directory).unwrap_or_else(|| {
        cwd.ancestors()
            .find(|p| p.join(".git").exists())
            .unwrap_or(&cwd)
            .to_owned()
    });
    if !cwd.starts_with(&root) {
        invalid(TOOL)
    }
    let mut entries: Vec<PathBuf> = vec![];
    let mut warnings = vec![];
    for dir in cwd.ancestors() {
        let mut add = |relative: &str, folder: bool| {
            let p = dir.join(relative);
            if !safe_path(&p) {
                warnings.push(format!("Skipped symlink: {}", p.display()));
                return;
            }
            match p.symlink_metadata() {
                Ok(m) if (folder && m.is_dir()) || (!folder && m.is_file()) => entries.push(p),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => warnings.push(format!("Cannot inspect {}", p.display())),
            }
        };
        match mode.as_deref() {
            Some("--memory") => {
                for f in [
                    "MEMORY.md",
                    ".claude/MEMORY.md",
                    ".codex/MEMORY.md",
                    "docs/lessons.md",
                ] {
                    add(f, false)
                }
            }
            Some("--archive") => {
                for f in [".claude/memory", ".codex/memory", "docs/archive"] {
                    add(f, true)
                }
            }
            Some("--denials") => {
                for f in [
                    ".claude/settings.json",
                    ".claude/settings.local.json",
                    ".codex/config.toml",
                    ".codex/rules",
                    "AGENTS.override.md",
                    "AGENTS.md",
                    "CLAUDE.md",
                ] {
                    add(f, f.ends_with("/rules"))
                }
            }
            _ => {
                if name.is_none() {
                    for f in [
                        "AGENTS.override.md",
                        "AGENTS.md",
                        "CLAUDE.md",
                        ".claude/harness/TOOLBOX.md",
                    ] {
                        add(f, false)
                    }
                }
                for d in [
                    ".agents/skills",
                    ".claude/skills",
                    ".codex/skills",
                    ".claude/commands",
                    ".codex/prompts",
                ] {
                    if let Some(n) = &name {
                        if d.ends_with("skills") {
                            add(&format!("{d}/{n}/SKILL.md"), false)
                        } else {
                            add(&format!("{d}/{n}.md"), false)
                        }
                    } else {
                        add(d, true)
                    }
                }
            }
        }
        if dir == root {
            break;
        }
    }
    let code = if entries.is_empty() || !warnings.is_empty() {
        3
    } else {
        0
    };
    emit(
        TOOL,
        code,
        json!({"root":root,"paths":entries}),
        warnings,
        json!([]),
    )
}
