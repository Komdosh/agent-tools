use agent_tools::{args, emit, invalid, read_file};
use serde::{
    Deserialize,
    de::{DeserializeOwned, Error, IgnoredAny, MapAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::SystemTime,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const TOOL: &str = "agent-evidence";
const HELP: &str = "Evaluate local requirements against recorded checks. No network or independent live verification.
agent-evidence --requirements criteria.json --context context.json --tests tests.json --observations checks.json
Use agent-context and agent-test-results v1 output. See docs/evidence.md for input formats.";
const CHECKS: [&str; 6] = ["tests", "ci", "merge", "artifact", "deployment", "http"];
const MAX_OBSERVATIONS: usize = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema_version: u8,
    revision: String,
    run_id: String,
    task: String,
    target: String,
    digest: String,
    since: String,
    endpoint: Option<String>,
    field: Option<String>,
    requirements: Vec<Criterion>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Criterion {
    id: String,
    text: String,
    checks: Vec<String>,
    #[serde(default, deserialize_with = "required_sources")]
    required_sources: BTreeMap<String, Vec<String>>,
    not_applicable: Option<String>,
}

// A plain map silently replaces a repeated check, which could drop required jobs.
fn required_sources<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    struct Sources;
    impl<'de> Visitor<'de> for Sources {
        type Value = BTreeMap<String, Vec<String>>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("observation checks and their required source IDs")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut checks = BTreeMap::new();
            while let Some((check, ids)) = map.next_entry::<String, Vec<String>>()? {
                if check == "tests"
                    || !CHECKS.contains(&check.as_str())
                    || !(1..=MAX_OBSERVATIONS).contains(&ids.len())
                    || !ids.iter().all(|s| id(s))
                    || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
                    || checks.insert(check, ids).is_some()
                {
                    return Err(A::Error::custom("invalid or duplicate source selection"));
                }
            }
            if checks.is_empty() {
                return Err(A::Error::custom("empty source selection"));
            }
            Ok(checks)
        }
    }
    input.deserialize_map(Sources)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Records {
    schema_version: u8,
    observations: Vec<Record>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Record {
    Known(Box<Observation>),
    Invalid(IgnoredAny),
}
#[derive(Deserialize)]
struct Observation {
    source: String,
    run_id: String,
    revision: String,
    target: String,
    at: String,
    url: Option<String>,
    #[serde(flatten)]
    fact: Fact,
}
#[derive(Deserialize)]
#[serde(tag = "check", rename_all = "snake_case", deny_unknown_fields)]
enum Fact {
    Ci {
        exit_code: u8,
    },
    Merge {
        merged: bool,
    },
    Artifact {
        digest: String,
    },
    Deployment {
        digest: String,
        healthy: bool,
    },
    Http {
        digest: String,
        endpoint: String,
        field: String,
        status_code: u16,
        present: bool,
    },
}
fn id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
fn hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn revision(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && hex(s)
}
fn digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && hex(s))
}
fn endpoint(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
}
fn timestamp(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 256 && !s.chars().any(char::is_control)
}

impl Plan {
    fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        self.schema_version == 1
            && revision(&self.revision)
            && id(&self.run_id)
            && id(&self.task)
            && id(&self.target)
            && digest(&self.digest)
            && self.endpoint.as_deref().is_none_or(endpoint)
            && self.field.as_deref().is_none_or(id)
            && (1..=128).contains(&self.requirements.len())
            && self.requirements.iter().all(|c| {
                id(&c.id)
                    && ids.insert(&c.id)
                    && label(&c.text)
                    && c.required_sources.keys().all(|k| c.checks.contains(k))
                    && match &c.not_applicable {
                        Some(why) => label(why) && c.checks.is_empty(),
                        None => {
                            !c.checks.is_empty()
                                && c.checks.iter().collect::<BTreeSet<_>>().len() == c.checks.len()
                                && c.checks.iter().all(|k| {
                                    CHECKS.contains(&k.as_str())
                                        && (k != "http"
                                            || (self.endpoint.is_some() && self.field.is_some()))
                                })
                        }
                    }
            })
    }
}
// Field order preserves the sorted keys in the v1 JSON output.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum Source<'a> {
    Input {
        input: &'static str,
    },
    Observation {
        at: &'a str,
        check: &'static str,
        digest: Option<&'a str>,
        index: usize,
        input: &'static str,
        revision: &'a str,
        run_id: &'a str,
        source: &'a str,
        status: &'static str,
        target: &'a str,
    },
}
#[derive(Default)]
struct Evidence {
    sources: Vec<usize>,
    passed: bool,
    failed: bool,
    gap: Option<&'static str>,
}
type Outcome = Result<bool, &'static str>;
type Observations<'a> = BTreeMap<(&'a str, &'a str), Vec<(usize, Outcome)>>;
impl Evidence {
    fn add(&mut self, index: usize, result: Outcome) {
        self.sources.push(index);
        match result {
            Ok(true) => self.passed = true,
            Ok(false) => self.failed = true,
            Err(reason) => self.gap = Some(reason),
        }
    }
    fn selected(kind: &str, required: &[String], observations: &Observations) -> Self {
        let mut evidence = Self::default();
        for id in required {
            if let Some(matches) = observations.get(&(kind, id.as_str())) {
                for &(index, outcome) in matches {
                    evidence.add(index, outcome);
                }
                if matches.len() > 1 {
                    evidence.gap = Some("duplicate observation");
                }
            }
        }
        evidence.passed =
            !evidence.failed && evidence.gap.is_none() && evidence.sources.len() == required.len();
        evidence.sources.sort_unstable();
        evidence
    }
    fn status(&self) -> &'static str {
        if self.failed {
            "fail"
        } else if self.passed {
            "pass"
        } else {
            "unverified"
        }
    }
    fn reason(&self, kind: &str) -> &'static str {
        match (self.passed, self.failed) {
            (true, true) => "conflicting outcomes",
            (true, false) => "matched",
            (false, true) => match kind {
                "tests" => "failed tests",
                "ci" => "nonzero exit code",
                "merge" => "not merged",
                "deployment" => "unhealthy deployment",
                _ => "HTTP status outside 2xx or missing field",
            },
            _ => self.gap.unwrap_or("missing observation"),
        }
    }
}
impl Observation {
    fn evaluate(&self, p: &Plan, since: OffsetDateTime) -> Option<(&'static str, Outcome)> {
        let at = timestamp(&self.at)?;
        if self.at.len() > 64
            || !id(&self.source)
            || !id(&self.run_id)
            || !revision(&self.revision)
            || !id(&self.target)
            || self.url.as_ref().is_some_and(|s| {
                s.len() > 2048
                    || s.ends_with("://")
                    || s.chars().any(char::is_control)
                    || !(s.starts_with("https://") || s.starts_with("http://"))
                    || s.chars().any(char::is_whitespace)
            })
        {
            return None;
        }
        let (kind, hash, outcome) = match &self.fact {
            Fact::Ci { exit_code } => ("ci", None, Ok(*exit_code == 0)),
            Fact::Merge { merged } => ("merge", None, Ok(*merged)),
            Fact::Artifact { digest } => ("artifact", Some(digest), Ok(true)),
            Fact::Deployment { digest, healthy } => ("deployment", Some(digest), Ok(*healthy)),
            Fact::Http {
                digest,
                endpoint: path,
                field,
                status_code,
                present,
            } => {
                if !endpoint(path) || !id(field) || !(100..600).contains(status_code) {
                    return None;
                }
                (
                    "http",
                    Some(digest),
                    if Some(path) != p.endpoint.as_ref() {
                        Err("endpoint mismatch")
                    } else if Some(field) != p.field.as_ref() {
                        Err("field mismatch")
                    } else {
                        Ok((200..300).contains(status_code) && *present)
                    },
                )
            }
        };
        if hash.is_some_and(|h| !digest(h)) {
            return None;
        }
        let result = if self.revision != p.revision {
            Err("revision mismatch")
        } else if self.run_id != p.run_id {
            Err("run mismatch")
        } else if self.target != p.target {
            Err("target mismatch")
        } else if at < since {
            Err("stale observation")
        } else if at > OffsetDateTime::from(SystemTime::now()) {
            Err("future observation")
        } else if hash.is_some_and(|h| h != &p.digest) {
            Err("digest mismatch")
        } else {
            outcome
        };
        Some((kind, result))
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    schema_version: u8,
    tool: String,
    status: String,
    data: T,
    warnings: Vec<IgnoredAny>,
    sources: Vec<Value>,
}
impl<T> Envelope<T> {
    fn valid(&self, name: &str) -> bool {
        self.schema_version == 1
            && self.tool == name
            && (self.status != "pass" || self.warnings.is_empty())
            && matches!(self.status.as_str(), "pass" | "fail" | "incomplete")
    }
}
#[derive(Deserialize)]
struct Context {
    kind: String,
    revision: Option<String>,
}
#[derive(Deserialize)]
struct Tests {
    omitted: Option<u64>,
    total: u64,
    passed: u64,
    failed: u64,
    skipped: u64,
    failures: Vec<IgnoredAny>,
    provenance: Option<Provenance>,
}
#[derive(Deserialize)]
struct Provenance {
    run_id: String,
    revision: String,
    task: String,
    matched: bool,
}

fn tests(p: &Plan, t: &Envelope<Tests>, bad: &mut bool) -> Result<bool, &'static str> {
    let d = &t.data;
    if !t.valid("agent-test-results")
        || d.passed
            .checked_add(d.failed)
            .and_then(|n| n.checked_add(d.skipped))
            != Some(d.total)
        || (t.status == "pass"
            && (d.failed != 0
                || !d.failures.is_empty()
                || d.passed == 0
                || d.omitted != Some(0)
                || t.sources.is_empty()
                || t.sources.iter().enumerate().any(|(i, source)| {
                    source["id"] != i + 1
                        || !source["sha256"]
                            .as_str()
                            .is_some_and(|s| s.len() == 64 && hex(s))
                })))
        || (t.status == "fail" && d.failed == 0)
    {
        *bad = true;
    }
    let Some(r) = &d.provenance else {
        return Err("missing test provenance");
    };
    if !r.matched {
        return Err("unmatched test provenance");
    }
    if r.revision != p.revision {
        return Err("test revision mismatch");
    }
    if r.run_id != p.run_id {
        return Err("test run mismatch");
    }
    if r.task != p.task {
        return Err("test task mismatch");
    }
    if d.failed > 0 || !d.failures.is_empty() {
        return Ok(false);
    }
    if t.status != "pass" || *bad {
        return Err("incomplete test result");
    }
    Ok(true)
}
fn load<T: DeserializeOwned>(files: &BTreeMap<String, String>, flag: &str) -> Option<T> {
    serde_json::from_slice(&read_file(files[flag].as_ref())?).ok()
}
fn reject(which: &str) -> ! {
    emit(
        TOOL,
        2,
        json!({}),
        vec![format!("Check {which} format and file access.")],
        json!([]),
    )
}

fn main() {
    let flags = ["--requirements", "--context", "--tests", "--observations"];
    let a = args(TOOL, HELP, &flags);
    if a.len() != flags.len() {
        invalid(TOOL)
    }
    let files = BTreeMap::from_iter(a);
    if files.len() != flags.len() {
        invalid(TOOL)
    }
    let mut p: Plan = load(&files, flags[0])
        .filter(Plan::valid)
        .unwrap_or_else(|| reject(flags[0]));
    let since = timestamp(&p.since).unwrap_or_else(|| reject(flags[0]));
    let mut warnings = vec![];
    let mut bad = false;
    let mut checks = BTreeMap::<&str, Evidence>::new();

    let mut test_bad = false;
    let result = match load::<Envelope<Tests>>(&files, flags[2]) {
        Some(t) => tests(&p, &t, &mut test_bad),
        None => {
            test_bad = true;
            Err("invalid tests input")
        }
    };
    checks.entry("tests").or_default().add(1, result);
    if test_bad {
        bad = true;
        warnings.push("Check --tests output and counts.".into())
    }
    let context_ok = match load::<Envelope<Context>>(&files, flags[1]) {
        Some(c)
            if c.valid("agent-context")
                && c.data.revision.as_deref().is_none_or(revision)
                && (c.status != "pass"
                    || (c.sources.len() == 1
                        && c.sources[0]["path"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                        && (c.data.kind == "repository"
                            || (c.data.revision.is_none()
                                && matches!(c.data.kind.as_str(), "outside" | "workspace"))))) =>
        {
            c.status == "pass" && c.data.revision.as_ref() == Some(&p.revision)
        }
        _ => {
            bad = true;
            warnings.push("Check --context output.".into());
            false
        }
    };
    if !context_ok {
        warnings.push("Context revision missing or mismatched.".into())
    }
    let records = match load::<Records>(&files, flags[3]) {
        Some(r) if r.schema_version == 1 && r.observations.len() <= MAX_OBSERVATIONS => {
            r.observations
        }
        _ => {
            bad = true;
            warnings.push("Check --observations document.".into());
            vec![]
        }
    };
    let brief = agent_tools::brief();
    let mut issues = BTreeMap::new();
    let mut sources = Vec::with_capacity(if brief { 2 } else { records.len() + 2 });
    sources.push(Source::Input { input: "context" });
    sources.push(Source::Input { input: "tests" });
    let mut seen = Observations::new();
    let mut artifact = None;
    let mut artifact_conflict = false;
    for (i, record) in records.iter().enumerate() {
        let parsed = match record {
            Record::Known(o) => o.evaluate(&p, since).map(|result| (o, result)),
            _ => None,
        };
        let Some((o, (kind, result))) = parsed else {
            bad = true;
            warnings.push(format!("Invalid observations[{i}]."));
            continue;
        };
        let matches = seen.entry((kind, &o.source)).or_default();
        if !matches.is_empty() {
            bad = true;
            warnings.push(format!("Duplicate source for {kind} at observations[{i}]."));
        }
        matches.push((sources.len(), result));
        if let Fact::Artifact { digest } = &o.fact
            && (result.is_ok() || result == Err("digest mismatch"))
            && artifact.replace(digest).is_some_and(|h| h != digest)
        {
            bad = true;
            artifact_conflict = true;
        }
        checks.entry(kind).or_default().add(sources.len(), result);
        let digest = match &o.fact {
            Fact::Artifact { digest }
            | Fact::Deployment { digest, .. }
            | Fact::Http { digest, .. } => Some(digest.as_str()),
            _ => None,
        };
        let status = match result {
            Ok(true) => "pass",
            Ok(false) => "fail",
            Err(reason) => reason,
        };
        if brief {
            if status != "pass" {
                issues.insert(i, (kind, status));
            }
        } else {
            sources.push(Source::Observation {
                input: "observations",
                index: i,
                check: kind,
                source: &o.source,
                at: &o.at,
                run_id: &o.run_id,
                target: &o.target,
                revision: &o.revision,
                digest,
                status,
            });
        }
    }
    if artifact_conflict {
        warnings.push("Conflicting artifacts for this run.".into());
    }
    for (k, v) in &checks {
        if v.failed && v.passed {
            let mut consumers = p
                .requirements
                .iter()
                .filter(|c| c.checks.iter().any(|key| key == k))
                .peekable();
            if consumers.peek().is_some() && consumers.all(|c| c.required_sources.contains_key(*k))
            {
                continue;
            }
            bad = true;
            warnings.push(format!("Conflicting {k} outcomes."))
        }
    }
    let mut failed = false;
    let mut incomplete = false;
    let mut requirements = Vec::with_capacity(p.requirements.len());
    p.requirements.sort_by(|a, b| a.id.cmp(&b.id));
    for c in p.requirements {
        let mut details = if brief {
            json!({})
        } else {
            Value::Array(Vec::with_capacity(c.checks.len()))
        };
        let mut negative = false;
        let mut missing = !context_ok;
        for k in CHECKS {
            if !c.checks.iter().any(|key| key == k) {
                continue;
            }
            let mut selected;
            let e = if let Some(ids) = c.required_sources.get(k) {
                selected = Evidence::selected(k, ids, &seen);
                &mut selected
            } else {
                checks.entry(k).or_default()
            };
            if k == "artifact" && artifact_conflict {
                e.passed = false;
                e.gap = Some("conflicting artifacts");
            }
            negative |= e.failed;
            missing |= !e.passed;
            if brief {
                details[k] = if e.status() == "pass" {
                    json!("pass")
                } else {
                    json!([e.status(), e.reason(k)])
                };
            } else {
                details.as_array_mut().unwrap().push(
                    json!({"check":k,"status":e.status(),"reason":e.reason(k),"sources":e.sources}),
                );
            }
        }
        let status = if c.not_applicable.is_some() {
            "not_applicable"
        } else if negative {
            failed = true;
            "fail"
        } else if missing {
            incomplete = true;
            "unverified"
        } else {
            "pass"
        };
        let mut requirement = json!({"id":c.id,"status":status});
        if !brief {
            requirement["text"] = Value::String(c.text);
        }
        if !brief || c.not_applicable.is_some() {
            requirement["not_applicable"] = json!(c.not_applicable);
        }
        requirement["checks"] = details;
        requirements.push(requirement);
    }
    let code = if bad {
        2
    } else if failed {
        1
    } else if incomplete {
        3
    } else {
        0
    };
    let mut data = json!({});
    if brief {
        data["observed"] = json!(records.len());
        if !issues.is_empty() {
            data["observations"] = json!(issues);
        }
    }
    data["requirements"] = Value::Array(requirements);
    emit(TOOL, code, data, warnings, sources)
}
