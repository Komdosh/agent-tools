use serde_json::{Value, json};
use std::{env, os::unix::fs::PermissionsExt, path::PathBuf, process::Command, time::Duration};

const HELP:&str="agent-doctor [--task TOPIC | --profile core|infra|ios|all] [--compact] [--strict] [--timeout 1..15]
Local version checks only. Topics: search data diff k8s http lint logs bench watch ios evidence";
const TOPICS: &[(&str, &str)] = &[
    ("search", "rg fd ast-grep"),
    ("data", "jq yq duckdb"),
    ("diff", "dyff difft"),
    ("k8s", "kubectl helm kubeconform"),
    ("http", "curl hurl"),
    ("lint", "shellcheck shfmt hadolint"),
    ("logs", "rg jq yq duckdb rtk"),
    ("bench", "hyperfine"),
    ("watch", "watchexec"),
    ("ios", "xcodebuild xcbeautify"),
    (
        "evidence",
        "agent-context agent-test-results agent-evidence",
    ),
];

fn find(name: &str) -> Option<PathBuf> {
    if name.starts_with("agent-") {
        return Some(
            env::current_exe()
                .ok()?
                .canonicalize()
                .ok()?
                .parent()?
                .join(name),
        )
        .filter(|p| p.is_file());
    }
    env::split_paths(&env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn probe(name: &str, timeout: Duration) -> Value {
    let Some(path) = find(name) else {
        return json!({"status":"missing"});
    };
    let flags = match name {
        "kubectl" => &["version", "--client"][..],
        "helm" => &["version", "--short"],
        "shfmt" => &["--version"],
        "dyff" => &["version"],
        "kubeconform" => &["-v"],
        "xcodebuild" => &["-version"],
        _ => &["--version"],
    };
    let mut cmd = Command::new(&path);
    cmd.args(flags)
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C");
    let Some(bytes) = agent_tools::capture_with_timeout(&mut cmd, timeout) else {
        return json!({"status":"unavailable","path":path});
    };
    let output = String::from_utf8_lossy(&bytes);
    let version = output
        .lines()
        .take(4)
        .flat_map(|l| l.split(|c: char| !c.is_ascii_digit() && c != '.'))
        .find(|s| {
            s.len() <= 40 && s.split('.').count() >= 2 && s.split('.').all(|n| !n.is_empty())
        });
    let Some(version) = version else {
        return json!({"status":"unknown","path":path});
    };
    let hint = match name {
        "agent-context" => "inspect checkout with --path . --brief",
        "agent-test-results" => "triage reports with --input FILE --brief",
        "agent-evidence" => "evaluate full records with --brief",
        "rg" => "search text",
        "fd" => "find files",
        "ast-grep" => "match syntax",
        "jq" => "query JSON",
        "yq" => "query YAML",
        "duckdb" => "aggregate data",
        "dyff" => "compare YAML",
        "difft" => "compare syntax",
        "kubectl" => "inspect Kubernetes",
        "helm" => "render charts",
        "kubeconform" => "validate manifests",
        "curl" => "probe HTTP",
        "hurl" => "check HTTP assertions",
        "shellcheck" => "lint shell",
        "shfmt" => "format shell",
        "hadolint" => "lint Dockerfiles",
        "rtk" => "sample logs",
        "hyperfine" => "benchmark commands",
        "watchexec" => "rerun on change",
        "xcodebuild" => "build or test",
        "xcbeautify" => "format build output",
        _ => "local version",
    };
    json!({"status":"ok","version":version,"path":path,"use_for":hint})
}
fn invalid() -> ! {
    eprintln!("{HELP}");
    std::process::exit(2)
}
fn main() {
    let standalone = env::args_os().len() == 2;
    let mut args = env::args_os()
        .skip(1)
        .map(|a| a.into_string().unwrap_or_else(|_| invalid()));
    let mut task = None;
    let mut profile = None;
    let mut strict = false;
    let mut compact = false;
    let mut seconds = 2;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" if standalone => {
                println!("agent-doctor {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" if standalone => {
                println!("{HELP}");
                return;
            }
            "--compact" => compact = true,
            "--strict" => strict = true,
            "--task" if task.is_none() && profile.is_none() => {
                task = Some(args.next().unwrap_or_else(|| invalid()))
            }
            "--profile" if task.is_none() && profile.is_none() => {
                profile = Some(args.next().unwrap_or_else(|| invalid()))
            }
            "--timeout" => {
                seconds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v| (1..=15).contains(v))
                    .unwrap_or_else(|| invalid())
            }
            _ => invalid(),
        }
    }
    let mut names = vec![];
    let mut result = json!({"tools":{}});
    if let Some(topic) = task {
        let (_, names_str) = TOPICS
            .iter()
            .find(|(t, _)| *t == topic)
            .unwrap_or_else(|| invalid());
        names.extend(names_str.split_whitespace());
        result["task"] = json!(topic);
    } else {
        let p = profile.as_deref().unwrap_or("core");
        names.extend(["git", "cargo", "rustc", "rg", "fd", "jq"]);
        match p {
            "core" => (),
            "ios" => names.extend(["xcodebuild", "xcbeautify"]),
            "infra" => names.extend(["docker", "kubectl", "helm", "kubeconform"]),
            "all" => {
                names.push("docker");
                for (_, tools) in TOPICS {
                    names.extend(tools.split_whitespace())
                }
            }
            _ => invalid(),
        }
        result["profile"] = json!(p);
    }
    names.sort_unstable();
    names.dedup();
    let mut failures = 0;
    for chunk in names.chunks(4) {
        std::thread::scope(|s| {
            let workers: Vec<_> = chunk
                .iter()
                .map(|name| {
                    (
                        *name,
                        s.spawn(move || probe(name, Duration::from_secs(seconds))),
                    )
                })
                .collect();
            for (name, w) in workers {
                let v = w.join().unwrap();
                failures += usize::from(v["status"] != "ok");
                result["tools"][name] = v;
            }
        });
    }
    if compact {
        println!("{result}")
    } else {
        println!("{result:#}")
    }
    if strict && failures > 0 {
        std::process::exit(1)
    }
}
