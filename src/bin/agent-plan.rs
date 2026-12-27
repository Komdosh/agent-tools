#[path = "agent-plan/markdown.rs"]
mod markdown;
use agent_tools::{brief, emit, read_file, safe_path, set_brief};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

const TOOL: &str = "agent-plan";
const FINISH: &str = "Run finish PASS EVIDENCE with a separate acceptance report.";
const ASSIGN: &str = "Run start-final TESTER CANDIDATE STAGE.";
const RECOVER: &str =
    "Restore the original separate verdict or run start-final TESTER CANDIDATE STAGE.";
const HELP: &str = "agent-plan FILE COMMAND [--brief]
agent-plan --markdown FILE.plan COMMAND
Markdown mode writes FILE.md and accepts one shell-quoted command per batch line.
add ID RESULT CHECK WEIGHT [DEPENDENCY ...]    WEIGHT 1..100
Pass dependencies separately, e.g. add Ship Release Approved 1 QA REV
priority ID P0..P9 | after ID [DEPENDENCY ...]
start ID OWNER | verify ID TOKEN EVIDENCE
block ID REASON | reopen ID REASON | retire ID REASON
finish PASS EVIDENCE | show | check | batch
New Markdown plans require start-final TESTER CANDIDATE STAGE before finish PASS FILE.
FILE must contain the assigned tester's whole-task JSON verdict (up to 1 MiB).
batch reads a JSON array of argument arrays (strings) from stdin.
Use a dedicated file in an existing directory. Limit 1 MiB, 1024 items.
Exit 0 success, 2 invalid input or storage error, 3 unfinished check.";

type Result<T, E = &'static str> = std::result::Result<T, E>;
type Command = (usize, Vec<String>);
type Ids = BTreeSet<String>;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Pending(Option<String>),
    Active { owner: String, token: String },
    Verified(String),
    Blocked(String),
    Retired(String),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    result: String,
    check: String,
    weight: u8,
    priority: u8,
    after: Ids,
    state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assigned: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    items: BTreeMap<String, Item>,
    acceptance: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    require_final: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    final_assignment: Option<markdown::Assignment>,
}

fn token() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| "Cannot create token")?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn dependencies(args: &[&str]) -> Result<Ids, String> {
    let mut ids = Ids::new();
    for &id in args {
        if !ids.insert(id.to_string()) {
            return Err(format!("Duplicate dependency {id:?}"));
        }
    }
    Ok(ids)
}

// Non-file references (e.g. ci:build/42) are opaque. Reports need not exist yet.
fn has_scheme(reference: &str) -> bool {
    reference.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    })
}

fn evidence_path(base: &Path, reference: &str) -> Option<PathBuf> {
    if has_scheme(reference) {
        return None;
    }
    let path = base.join(reference);
    let (mut normalized, suffix) = path
        .ancestors()
        .find_map(|prefix| Some((prefix.canonicalize().ok()?, path.strip_prefix(prefix).ok()?)))
        .unwrap_or_else(|| (PathBuf::new(), path.as_path()));
    for part in suffix.components() {
        if part == Component::ParentDir {
            normalized.pop();
        } else {
            normalized.push(part);
        }
    }
    Some(normalized)
}

impl Plan {
    fn acceptance_conflict(&self, base: &Path, evidence: &str) -> Option<String> {
        let evidence = evidence.trim();
        let path = evidence_path(base, evidence);
        let metadata = path.as_ref().and_then(|p| p.metadata().ok());
        self.items
            .iter()
            .find(|(_, item)| {
                let State::Verified(proof) = &item.state else {
                    return false;
                };
                let proof = proof.trim();
                if evidence == proof {
                    return true;
                }
                let (Some(path), Some(other)) = (&path, evidence_path(base, proof)) else {
                    return false;
                };
                path == &other
                    || metadata.as_ref().is_some_and(|m| {
                        other
                            .metadata()
                            .is_ok_and(|n| (m.dev(), m.ino()) == (n.dev(), n.ino()))
                    })
            })
            .map(|(id, _)| format!("Acceptance reuses evidence for item {id}."))
    }

    fn ready(&self, item: &Item) -> bool {
        matches!(item.state, State::Pending(_))
            && item.after.iter().all(|id| {
                self.items
                    .get(id)
                    .is_some_and(|i| matches!(i.state, State::Verified(_)))
            })
    }

    fn complete(&self) -> bool {
        self.items
            .values()
            .any(|i| matches!(i.state, State::Verified(_)))
            && self
                .items
                .values()
                .all(|i| matches!(i.state, State::Verified(_) | State::Retired(_)))
    }

    fn apply(
        &mut self,
        command: &[String],
        stale: &mut Ids,
        base: &Path,
        md: bool,
    ) -> Result<(), String> {
        if md
            && command
                .iter()
                .any(|a| a.contains(['\n', '\r', '\0']) || a.contains("<!--") || a == "--brief")
        {
            return Err("Invalid Markdown field".into());
        }
        if command
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 4096)
        {
            return Err("Expected nonempty arguments up to 4096 bytes".into());
        }
        let args: Vec<_> = command.iter().map(String::as_str).collect();
        let [op, id, rest @ ..] = args.as_slice() else {
            return Err("Missing arguments".into());
        };
        let id = *id;
        if let ("start-final", [candidate, stage]) = (*op, rest) {
            if !self.require_final || !self.complete() {
                return Err(
                    "Verify all live items in a new Markdown plan before start-final".into(),
                );
            }
            self.final_assignment = Some(markdown::Assignment::new(id, candidate, stage)?);
            self.acceptance = None;
            return Ok(());
        }
        if let ("finish", "PASS", [evidence]) = (*op, id, rest) {
            if !self.complete() || evidence.trim() == "-" {
                return Err("Verify all live items and supply separate acceptance evidence".into());
            }
            if let Some(error) = self.acceptance_conflict(base, evidence) {
                return Err(error);
            }
            if self.require_final {
                let assignment = self
                    .final_assignment
                    .as_mut()
                    .ok_or("Run start-final first")?;
                let path = evidence.trim();
                if self.acceptance.as_ref().is_some_and(|old| old != path) {
                    return Err("Run start-final before replacing a verdict".into());
                }
                assignment.sha256 = Some(assignment.digest(base, path)?);
                self.acceptance = Some(path.to_string());
            } else {
                self.acceptance = Some(evidence.to_string());
            }
            return Ok(());
        }
        let item = self.items.get(id);
        if item.is_some_and(|i| matches!(i.state, State::Retired(_))) {
            return Err("Retired item".into());
        }
        let ready = item.is_some_and(|i| self.ready(i));
        let invalidate = match (*op, rest, self.items.get_mut(id)) {
            ("add", [result, check, weight, deps @ ..], None) => {
                let weight = weight
                    .parse::<u8>()
                    .ok()
                    .filter(|w| (1..=100).contains(w))
                    .ok_or("Weight must be 1..100")?;
                if self.items.len() >= 1024
                    || id == "--brief"
                    || id.len() > 128
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                {
                    return Err("Invalid ID or plan full".into());
                }
                self.items.insert(
                    id.into(),
                    Item {
                        result: result.to_string(),
                        check: check.to_string(),
                        weight,
                        priority: 5,
                        after: dependencies(deps)?,
                        state: State::Pending(None),
                        assigned: None,
                    },
                );
                false
            }
            ("priority", [p], Some(i)) => {
                let [b'P', digit @ b'0'..=b'9'] = p.as_bytes() else {
                    return Err("Expected P0..P9".into());
                };
                i.priority = digit - b'0';
                return Ok(());
            }
            ("after", deps, Some(i)) => {
                let next = dependencies(deps)?;
                if next == i.after {
                    return Ok(());
                }
                i.after = next;
                true
            }
            ("start", [owner], Some(i)) if owner.trim() != "-" => {
                if let State::Active { owner: current, .. } = &i.state {
                    if current == owner {
                        return Ok(());
                    }
                    stale.insert(id.into());
                } else if !ready {
                    return Err("Item is not ready".into());
                }
                i.state = State::Active {
                    owner: owner.to_string(),
                    token: token()?,
                };
                false
            }
            ("verify", [attempt, evidence], Some(i)) if evidence.trim() != "-" => {
                if !matches!(&i.state, State::Active{token,..} if token == attempt) {
                    return Err("Stale or unknown attempt".into());
                }
                i.state = State::Verified(evidence.to_string());
                false
            }
            ("block" | "reopen" | "retire", [reason], Some(i)) => {
                if matches!(i.state, State::Active { .. } | State::Verified(_)) {
                    stale.insert(id.into());
                }
                i.state = match *op {
                    "block" => State::Blocked(reason.to_string()),
                    "retire" => State::Retired(reason.to_string()),
                    _ => State::Pending(Some(reason.to_string())),
                };
                true
            }
            _ => return Err("Invalid command, duplicate or unknown item".into()),
        };
        self.acceptance = None;
        self.final_assignment = None;
        if *op == "add" || *op == "after" || *op == "retire" {
            let item = &self.items[id];
            for dep in &item.after {
                if dep == id
                    || self
                        .items
                        .get(dep)
                        .is_none_or(|i| matches!(i.state, State::Retired(_)))
                {
                    return Err(format!(
                        "Missing, retired or self dependency {dep:?} for {id}. Pass IDs separately, e.g. QA REV"
                    ));
                }
            }
        }
        if invalidate {
            let mut affected = Ids::from([id.into()]);
            loop {
                let count = affected.len();
                for (key, item) in &self.items {
                    if !item.after.is_disjoint(&affected)
                        && !matches!(item.state, State::Retired(_))
                    {
                        if key == id {
                            return Err(format!("Dependency cycle for {id}"));
                        }
                        if *op == "retire" {
                            return Err("Redirect dependents first".into());
                        }
                        affected.insert(key.clone());
                    }
                }
                if affected.len() == count {
                    break;
                }
            }
            for key in affected {
                let i = self.items.get_mut(&key).unwrap();
                if matches!(i.state, State::Active { .. } | State::Verified(_)) {
                    stale.insert(key);
                    i.state = State::Pending(None);
                }
            }
        }
        Ok(())
    }
}

fn encode(plan: &Plan, md: bool) -> Result<Vec<u8>> {
    let data = serde_json::to_string(plan).map_err(|_| "Cannot encode plan")?;
    let header = if md && plan.require_final {
        "agent-markdown-v2"
    } else if md {
        "agent-markdown-v1"
    } else {
        "agent-plan-v1"
    };
    let bytes = format!("{header} {:x}\n{data}\n", Sha256::digest(data.as_bytes())).into_bytes();
    if bytes.len() > 1_048_576 {
        return Err("Plan exceeds 1 MiB");
    }
    Ok(bytes)
}

fn save(file: &Path, parent: &Path, data: &[u8]) -> Result<()> {
    let tmp = parent.join(format!(".agent-plan-{}", token()?));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| "Cannot create temporary file")?;
    if out
        .write_all(data)
        .and_then(|_| out.sync_all())
        .and_then(|_| fs::rename(&tmp, file))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
        return Err("Cannot save plan");
    }
    Ok(())
}

fn run(args: &[String], md: bool) -> Result<(u8, serde_json::Value), String> {
    let [path, op, rest @ ..] = args else {
        return Err("Expected FILE COMMAND".into());
    };
    let file = Path::new(path);
    if !safe_path(file) || file.file_name().is_none() {
        return Err("Unsafe plan path".into());
    }
    if md && file.extension().is_none_or(|x| x != "plan") {
        return Err("Use a .plan file".into());
    }
    let commands = match op.as_str() {
        "show" | "check" if rest.is_empty() => vec![],
        "batch" if rest.is_empty() => {
            let mut data = Vec::new();
            std::io::stdin()
                .take(1_048_577)
                .read_to_end(&mut data)
                .map_err(|_| "Cannot read batch")?;
            let batch: Vec<Command> = if md {
                markdown::batch(&data)?
            } else {
                serde_json::from_slice::<Vec<Vec<String>>>(&data)
                    .map_err(|e| format!("Expected JSON argument arrays at line {}", e.line()))?
                    .into_iter()
                    .enumerate()
                    .map(|(i, cmd)| (i + 1, cmd))
                    .collect()
            };
            if data.len() > 1_048_576 || batch.is_empty() || batch.len() > 1024 {
                return Err("Invalid batch size".into());
            }
            batch
        }
        _ => vec![(0, args[1..].to_vec())],
    };
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // The directory stays stable across atomic replacements of the plan.
    let directory = File::open(parent).map_err(|_| "Cannot open plan directory")?;
    directory.lock().map_err(|_| "Cannot lock plan directory")?;
    let exists = file.try_exists().map_err(|_| "Cannot inspect plan")?;
    let view = file.with_extension("md");
    let old_view = if md {
        markdown::current(&view, exists)?
    } else {
        None
    };
    let mut plan = if exists {
        let bytes = read_file(file).ok_or("Cannot read plan")?;
        let body = bytes
            .splitn(2, |&b| b == b'\n')
            .nth(1)
            .ok_or("Unknown plan format")?;
        let plan: Plan = serde_json::from_slice(body).map_err(|_| "Invalid plan")?;
        if encode(&plan, md)? != bytes {
            return Err("Unrecognized or edited plan".into());
        }
        plan
    } else if commands.is_empty() {
        return Err("Missing plan".into());
    } else {
        Plan {
            require_final: md,
            ..Plan::default()
        }
    };
    let previous = (md && !commands.is_empty()).then(|| plan.clone());
    let mut stale = Ids::new();
    let mut base = parent
        .canonicalize()
        .map_err(|_| "Cannot resolve plan directory")?;
    if md && base.ends_with("tasks") && file.ends_with("execution.plan") {
        base.pop();
    }
    let conflict = plan.acceptance.as_ref().and_then(|path| {
        if let Some(error) = plan.acceptance_conflict(&base, path) {
            let next = if plan.require_final { RECOVER } else { FINISH };
            return Some(format!("{error} {next}"));
        }
        if plan.require_final
            && !plan.final_assignment.as_ref().is_some_and(|assignment| {
                assignment
                    .digest(&base, path)
                    .is_ok_and(|hash| assignment.sha256.as_ref() == Some(&hash))
            })
        {
            return Some(RECOVER.to_string());
        }
        None
    });
    if conflict.is_some() {
        plan.acceptance = None;
        plan.final_assignment = None;
    }
    for (line, command) in &commands {
        plan.apply(command, &mut stale, &base, md)
            .map_err(|error| {
                if *line == 0 {
                    error
                } else if md {
                    format!("Batch line {line}: {error}")
                } else {
                    format!("Batch command {line}: {error}")
                }
            })?;
        if md {
            match command[0].as_str() {
                "start" => {
                    plan.items.get_mut(&command[1]).unwrap().assigned = Some(command[2].clone())
                }
                "add" => plan.items.get_mut(&command[1]).unwrap().priority = 1,
                _ => (),
            }
        }
    }
    let mut total = 0;
    let mut verified = 0;
    let mut weight = 0u32;
    let mut passed = 0u32;
    let mut attempts = BTreeMap::new();
    let mut ready = Vec::new();
    for (id, item) in &plan.items {
        if matches!(item.state, State::Retired(_)) {
            continue;
        }
        total += 1;
        weight += u32::from(item.weight);
        if matches!(item.state, State::Verified(_)) {
            verified += 1;
            passed += u32::from(item.weight);
        }
        if let State::Active { token, .. } = &item.state {
            attempts.insert(id, token);
        }
        if plan.ready(item) {
            ready.push(id);
        }
    }
    ready.sort_by_key(|id| plan.items[*id].priority);
    let finished = plan.acceptance.is_some() && plan.complete();
    let percent = if finished {
        100
    } else {
        ((100 * passed + weight / 2) / weight.max(1)).min(99)
    };
    let code = if op == "check" && !finished { 3 } else { 0 };
    let next = (code == 3).then(|| {
        if let Some(message) = conflict {
            message
        } else if total == 0 {
            "No live items. Run add ID RESULT CHECK WEIGHT.".into()
        } else if verified == total && plan.require_final {
            if plan.final_assignment.is_some() {
                "Run finish PASS FILE with the assigned tester's separate JSON verdict.".into()
            } else {
                ASSIGN.into()
            }
        } else if verified == total {
            FINISH.into()
        } else if let Some(id) = ready.first() {
            format!("Run start {id} OWNER.")
        } else if let Some((id, _)) = attempts.first_key_value() {
            format!("Complete the check for item {id} and run verify {id} TOKEN EVIDENCE.")
        } else {
            "Run show to see blocked items and resolve their blockers.".into()
        }
    });
    if md {
        let progress = format!("{percent}% · {verified}/{total} verified");
        let text = markdown::render(&plan, &progress);
        if markdown::current(&view, exists)? != old_view {
            return Err("View changed during update".into());
        }
        if !commands.is_empty() {
            save(file, parent, &encode(&plan, md)?)?;
        }
        if old_view.as_ref() != Some(&text) {
            save(&view, parent, text.as_bytes())
                .map_err(|_| "Plan saved but view failed. Run show before retrying.")?;
        }
        if op == "show" {
            print!("{text}");
        } else {
            print!(
                "{}",
                markdown::summary(
                    &plan,
                    previous.as_ref().unwrap_or(&plan),
                    &commands,
                    &progress,
                    &stale
                )
            );
            if let Some(message) = next {
                println!("next {message}");
            }
        }
        return Ok((code, serde_json::Value::Null));
    }
    let mut data = json!({"percent":percent,"verified":verified,"total":total,"attempts":attempts,"ready":ready,"finished":finished,"stale":stale});
    if let Some(message) = next {
        data["next"] = json!(message);
    }
    if !brief() || op == "show" {
        data["plan"] = json!(plan);
    }
    if !commands.is_empty() {
        save(file, parent, &encode(&plan, md)?)?;
    }
    Ok((code, data))
}

fn main() {
    let mut args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().unwrap_or_default())
        .collect();
    if args == ["--help"] {
        println!("{HELP}");
        return;
    }
    if args == ["--version"] {
        println!("{TOOL} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let md = args.first().is_some_and(|s| s == "--markdown");
    if md {
        args.remove(0);
    }
    if !md && args.last().is_some_and(|s| s == "--brief") {
        args.pop();
        set_brief();
    }
    match run(&args, md) {
        Ok((code, _)) if md => std::process::exit(code.into()),
        Ok((code, data)) => emit(TOOL, code, data, vec![], json!([])),
        Err(error) => emit(TOOL, 2, json!({}), vec![error], json!([])),
    }
}
