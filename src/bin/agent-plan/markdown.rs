use super::*;
use std::fmt::Write as _;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assignment {
    tester: String,
    candidate: String,
    stage: String,
    attempt: String,
    pub(super) sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
    verdict: String,
    scope: String,
    tester: String,
    attempt: String,
    candidate: String,
    stage: String,
    evidence: String,
}

impl Assignment {
    pub(super) fn new(tester: &str, candidate: &str, stage: &str) -> Result<Self> {
        if matches!(
            tester.trim().to_ascii_lowercase().as_str(),
            "root"
                | "main"
                | "author"
                | "implementer"
                | "self"
                | "komdosh-implementer"
                | "komdosh-backend-implementer"
                | "-"
        ) || candidate.trim() == "-"
            || stage.trim() == "-"
        {
            return Err("Supply an independent tester, candidate and stage");
        }
        Ok(Self {
            tester: tester.into(),
            candidate: candidate.into(),
            stage: stage.into(),
            attempt: token()?,
            sha256: None,
        })
    }

    pub(super) fn digest(&self, base: &Path, report: &str) -> Result<String> {
        let path = base.join(report);
        let invalid = "Expected a separate local verdict file up to 1 MiB";
        if report.split('/').next().is_some_and(|s| s.contains(':'))
            || !path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.nlink() == 1 && m.len() <= 1_048_576)
        {
            return Err(invalid);
        }
        let bytes = read_file(&path).ok_or(invalid)?;
        // Serde also accepts positional arrays for structs. Require a JSON object.
        if bytes.len() > 1_048_576 || !bytes.trim_ascii_start().starts_with(b"{") {
            return Err("Expected a JSON verdict object up to 1 MiB");
        }
        let verdict: Verdict =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid final verdict fields")?;
        if verdict.verdict != "PASS"
            || verdict.scope != "whole-task"
            || verdict.tester != self.tester
            || verdict.attempt != self.attempt
            || verdict.candidate != self.candidate
            || verdict.stage != self.stage
            || matches!(verdict.evidence.trim(), "" | "-")
        {
            return Err("Expected a whole-task PASS matching start-final with observations");
        }
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}

pub(super) fn batch(bytes: &[u8]) -> Result<Vec<Command>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Expected UTF-8")?;
    text.lines()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(index, line)| {
            let number = index + 1;
            if line.contains('\0') {
                return Err(format!("Batch line {number}: NUL in batch"));
            }
            // A hash in an issue ID is data, never a shell comment.
            let words = shlex::split(&line.replace('#', "\0"))
                .ok_or_else(|| format!("Batch line {number}: Malformed shell quoting"))?;
            Ok((
                number,
                words.into_iter().map(|s| s.replace('\0', "#")).collect(),
            ))
        })
        .collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
}

fn label(plan: &Plan, item: &Item) -> &'static str {
    match &item.state {
        State::Pending(_) if plan.ready(item) => "ready",
        State::Pending(_) => "waiting",
        State::Active { .. } => "active",
        State::Verified(_) => "verified",
        State::Blocked(_) => "blocked",
        State::Retired(_) => "retired",
    }
}

fn signature(body: &str) -> String {
    format!("<!-- agent-plan markdown v1 {:x} -->", Sha256::digest(body))
}

pub(super) fn current(view: &Path, has_plan: bool) -> Result<Option<String>> {
    if !safe_path(view) {
        return Err("Unsafe view");
    }
    if !view.try_exists().map_err(|_| "Cannot inspect view")? {
        return Ok(None);
    }
    let text = String::from_utf8(read_file(view).ok_or("Cannot read view")?)
        .map_err(|_| "Invalid view")?;
    let (marker, body) = text.split_once('\n').ok_or("Unrecognized view")?;
    if !has_plan || marker != signature(body) {
        return Err("Edited or unrelated view, or missing plan");
    }
    Ok(Some(text))
}

pub(super) fn render(plan: &Plan, progress: &str) -> String {
    let mut body = format!(
        "## TODO\n\n**{progress}**\n\n| ID | Priority | Status | Result | Check | Weight | After | Owner | Evidence or reason | Attempt |\n{}|\n",
        "|---".repeat(10)
    );
    let mut items: Vec<_> = plan.items.iter().collect();
    items.sort_by_key(|(_, i)| i.priority);
    for (id, i) in items {
        let (note, attempt) = match &i.state {
            State::Pending(s) => (s.as_deref().unwrap_or("-"), "-"),
            State::Active { token, .. } => ("-", token.as_str()),
            State::Verified(s) | State::Blocked(s) | State::Retired(s) => (s.as_str(), "-"),
        };
        let deps = if i.after.is_empty() {
            "-".into()
        } else if i.after.len() == 1 && i.after.contains("-") {
            "&#45;".into()
        } else {
            i.after.iter().cloned().collect::<Vec<_>>().join(", ")
        };
        writeln!(
            body,
            "| {id} | P{} | {} | {} | {} | {} | {deps} | {} | {} | {attempt} |",
            i.priority,
            label(plan, i),
            escape(&i.result),
            escape(&i.check),
            i.weight,
            escape(i.assigned.as_deref().unwrap_or("-")),
            escape(note)
        )
        .unwrap();
    }
    if let Some(a) = &plan.final_assignment {
        writeln!(
            body,
            "\nFinal tester {} · candidate {} · stage {} · attempt {}",
            escape(&a.tester),
            escape(&a.candidate),
            escape(&a.stage),
            a.attempt
        )
        .unwrap();
    }
    if let Some(proof) = &plan.acceptance {
        writeln!(body, "\nPASS {}", escape(proof)).unwrap();
    }
    format!("{}\n{body}", signature(&body))
}

pub(super) fn summary(
    plan: &Plan,
    previous: &Plan,
    commands: &[Command],
    progress: &str,
    stale: &Ids,
) -> String {
    let mut out = format!("{progress}\n");
    if commands.is_empty() {
        return out;
    }
    let mut changed = vec![];
    let mut unblocked = vec![];
    for (key, item) in &plan.items {
        let old = previous.items.get(key);
        let prior = old.map(|i| label(previous, i));
        let current = label(plan, item);
        if old != Some(item) || prior != Some(current) {
            changed.push(key.as_str());
        }
        if matches!(prior, Some("waiting" | "blocked")) && current == "ready" {
            unblocked.push(key.as_str())
        }
    }
    for (name, list) in [
        ("changed", changed),
        ("unblocked", unblocked),
        ("stale", stale.iter().map(String::as_str).collect()),
    ] {
        out.push_str(name);
        for id in list {
            write!(out, " {id}").unwrap();
        }
        out.push('\n');
    }
    let mut seen = BTreeSet::new();
    for (_, cmd) in commands {
        if cmd[0] == "start"
            && seen.insert(&cmd[1])
            && let State::Active { token, .. } = &plan.items[&cmd[1]].state
        {
            writeln!(out, "attempt {} {token}", cmd[1]).unwrap();
        }
    }
    if commands.iter().any(|(_, cmd)| cmd[0] == "start-final")
        && let Some(a) = &plan.final_assignment
    {
        writeln!(out, "attempt FINAL {}", a.attempt).unwrap();
    }
    out
}
