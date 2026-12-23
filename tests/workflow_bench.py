"""Measure compact workflows with disposable local data and explicit binaries."""
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

bin_dir = Path(sys.argv[1]).resolve()
os.environ.update(GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")


def invoke(tool, *args, expected=0, data=None):
    start = time.perf_counter_ns()
    run = subprocess.run([bin_dir / ("agent-" + tool), *args], input=data,
                         capture_output=True, timeout=30)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    assert run.returncode == expected, (tool, run)
    return elapsed, len(run.stdout), json.loads(run.stdout)


def measure(name, call):
    samples = [call(i) for i in range(23)][2:]
    assert all(v[2].get("status") == samples[0][2].get("status") for v in samples)
    print(name, round(statistics.median(v[0] for v in samples), 2),
          "ms", statistics.median(v[1] for v in samples), "bytes")


def write(path, value):
    Path(path).write_text(json.dumps(value))


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


with tempfile.TemporaryDirectory() as work:
    repo = Path(work).resolve() / "repo"
    repo.mkdir()
    os.chdir(repo)
    git("init", "-q", "--template=")
    git("-c", "user.name=Demo", "-c", "user.email=demo@example.org",
        "commit", "-qm", "test", "--allow-empty")
    run = dict(run_id="demo", revision=git("rev-parse", "HEAD"), task="test")
    xml = ("<testsuite>" + "".join(f'<testcase name="case{i}"/>' for i in range(1000))
           + "</testsuite>").encode()
    Path("report.xml").write_bytes(xml)
    write("run", dict(**run, reports=[dict(path="report.xml", sha256=hashlib.sha256(xml).hexdigest())]))
    write("criteria", dict(**run, schema_version=1, target="demo", digest="sha256:" + "1"*64,
                           since="2026-01-01T00:00:00Z",
                           requirements=[dict(id="AC", text="Tests", checks=["tests"])]))
    write("obs", dict(schema_version=1, observations=[]))
    for folder in ("active", "base", ".agents/skills/build"):
        Path(folder).mkdir(parents=True)
        Path(folder, "SKILL.md").write_text("Example")
    batch = [["add", f"A{i}", "Check package", "All tests pass", "1"] for i in range(50)]
    invoke("plan", "sample.plan", "batch", data=json.dumps(batch).encode())
    measure("doctor", lambda _: invoke("doctor", "--task", "evidence", "--compact", "--strict"))
    measure("workspace", lambda _: invoke("workspace", "build", "--brief"))
    measure("lock", lambda _: invoke("lock", "--store", "store", "status"))
    measure("pin", lambda _: invoke("pin", "tools"))
    measure("skills", lambda _: invoke("skills", "status", "--active", "active", "--base", "base", "--brief"))
    for opts in ([], ["--brief"]):
        measure("plan " + " ".join(opts), lambda _: invoke("plan", "sample.plan", "check", *opts, expected=3))
    measure("check", lambda i: invoke("check", f"../out{i}", "criteria", "obs", "run", "report.xml"))
    result = Path("../out22")
    assert json.loads((result / "tests.json").read_text())["data"]["passed"] == 1000
    assert all((result / (s + ".exit")).read_text().strip() == "0" for s in ("tests", "context", "evidence"))
    os.chdir(repo.parent)
