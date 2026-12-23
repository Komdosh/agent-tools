"""Fixture-specific command comparisons. No timing thresholds."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

os.environ.update(GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1", LC_ALL="C")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def compare(name, args, expected, check):
    tool, *flags = args
    old = str(baseline / tool)
    new = shutil.which(tool)
    assert new and baseline.resolve() != Path(new).parent.resolve()
    modes = {"old": [old, *flags], "full": [new, *flags], "brief": [new, *flags, "--brief"]}
    times = {key: [] for key in modes}
    order = list(modes)
    for _ in range(63):
        results = {}
        for key in order:
            start = time.perf_counter_ns()
            r = subprocess.run(modes[key], capture_output=True)
            times[key].append((time.perf_counter_ns() - start) / 1e6)
            assert r.returncode == expected, r
            results[key] = r.stdout, r.stderr
        order = order[1:] + order[:1]
        assert results["old"] == results["full"]
        stdout, stderr = results["brief"]
        assert not stderr and check(results["full"][0])
        full, brief = json.loads(results["full"][0]), json.loads(stdout)
        assert brief["status"] == full["status"]
        assert brief.get("warnings", []) == full["warnings"]
        data = full["data"]
        if tool == "agent-test-results":
            for k in ("total", "failed", "skipped", "passed", "provenance", "omitted"):
                assert brief[k] == data[k]
            assert brief.get("failures", []) == [
                {k: v for k, v in f.items() if v != ""} for f in data["failures"]]
        elif tool == "agent-context":
            for k in ("root", "revision", "head", "worktree", "staged", "unstaged", "untracked", "conflicted"):
                assert brief[k] == data[k]
        else:
            required = {"tests": "pass", "deployment": ["unverified", "digest mismatch"]}
            if name == "evidence-512":
                required["ci"] = "pass"
            assert brief["observed"] == (512 if name == "evidence-512" else 1)
            assert brief["requirements"][0]["checks"] == required
            assert brief["requirements"][0]["status"] == "unverified"
            assert brief["observations"] == {"0": ["deployment", "digest mismatch"]}
    for key in modes:
        out, err = results[key]
        args_text = " ".join([tool, *modes[key][1:]])
        tokens = [len(enc.encode_ordinary(text)) for text in (args_text, out.decode(), err.decode())]
        print(name, key, len(out), len(err), sum(tokens[1:]), sum(tokens),
              round(statistics.median(times[key]), 3),
              sum(t < old for t, old in zip(times[key], times["old"])))


def measure(name, commands, expected, check):
    if baseline and commands[0][0].startswith("agent-"):
        compare(name, commands[0], expected[0], check)
        return
    elapsed = []
    for _ in range(11):
        start = time.perf_counter_ns()
        runs = [subprocess.run(args, capture_output=True) for args in commands]
        elapsed.append((time.perf_counter_ns() - start) / 1e6)
        assert [p.returncode for p in runs] == expected, runs
        stdout = b"".join(p.stdout for p in runs)
        assert check(stdout), stdout[:2000]
    print(name, len(commands), sum(len(" ".join(c).encode()) for c in commands), len(stdout), sum(len(p.stderr) for p in runs),
          round(statistics.median(elapsed), 2))


def bench():
    xml = Path("run.xml")
    xml.write_text('<testsuite tests="10000" failures="1">\n' + "".join(
        f'<testcase name="t{i}">' + ("<failure/>" if i == 7011 else "") + "</testcase>\n"
        for i in range(1, 10001)) + "</testsuite>\n")
    print("XML bytes", xml.stat().st_size)
    measure("xpath", [["xmllint", "--xpath", q, "run.xml"] for q in
           ("count(//testcase)", "//testcase[failure]/@name")], [0, 0],
           lambda b: b.split() == [b"10000", b'name="t7011"'])
    measure("reports", [["agent-test-results", "--input", "run.xml"]], [1],
            lambda b: (d := json.loads(b)["data"])["total"] == 10000 and d["failed"] == 1
            and d["failures"][0]["name"] == "t7011")

    output("git", "init", "-q", "--template=", "service")
    output("git", "-C", "service", "-c", "user.name=Example", "-c",
           "user.email=demo@example.org", "commit", "-qm", "initial", "--allow-empty")
    rev = output("git", "-C", "service", "rev-parse", "HEAD")
    output("git", "-C", "service", "worktree", "add", "-q", "--detach", "../linked")
    Path("linked/a").write_text("one")
    output("git", "-C", "linked", "add", "a")
    Path("linked/a").write_text("two")
    Path("linked/b").touch()
    root = str(Path("linked").resolve())
    git = ["git", "--no-optional-locks", "-C", "linked"]
    measure("git", [git + ["status", "--porcelain=v2", "-b"], git + ["rev-parse", "--show-toplevel"]],
            [0, 0], lambda b: all(s.encode() in b for s in (rev, root, "(detached)", "1 AM ", "? b")))
    measure("context", [["agent-context", "--path", "linked"]], [0],
            lambda b: (d := json.loads(b)["data"])["revision"] == rev and d["root"] == root
            and d["head"] == "detached" and d["staged"] == d["unstaged"] == d["untracked"] == 1)

    def save(name, value):
        Path(name).write_text(json.dumps(value))

    save("ctx", json.loads(output("agent-context", "--path", "linked")))
    Path("ok.xml").write_text('<testsuite><testcase name="ok"/></testsuite>')
    save("manifest", dict(revision=rev, run_id="demo", task="unit", reports=[
        dict(path="ok.xml", sha256=hashlib.sha256(Path("ok.xml").read_bytes()).hexdigest())]))
    save("tests", json.loads(output("agent-test-results", "--input", "ok.xml", "--run-manifest", "manifest")))
    save("criteria", dict(schema_version=1, revision=rev, run_id="demo", task="unit", target="stage",
         since="2025-01-01T00:00:00Z", digest="sha256:" + "a"*64,
         requirements=[dict(id="AC", text="Delivery", checks=["tests", "deployment"])]))
    save("obs", dict(schema_version=1, observations=[dict(check="deployment", healthy=True,
         revision=rev, run_id="demo", target="stage", at="2025-01-02T00:00:00Z",
         digest="sha256:" + "b"*64, source="sim")]))
    print("JSON bytes", sum(Path(n).stat().st_size for n in ["criteria", "ctx", "tests", "obs"]))
    test = '''.[0] as $p | .[2] as $t | .[1].data.revision == $p.revision and
      $t.status == "pass" and ($t.data.provenance | .matched and .revision == $p.revision
      and .run_id == $p.run_id and .task == $p.task)'''
    deploy = '''.[0] as $p | .[1].observations[0] | .healthy and .revision == $p.revision
      and .run_id == $p.run_id and .target == $p.target and .at >= $p.since and .digest != $p.digest'''
    measure("jq", [["jq", "-se", test, "criteria", "ctx", "tests"],
                   ["jq", "-se", deploy, "criteria", "obs"]], [0, 0], lambda b: b.split() == [b"true"]*2)
    measure("combined-jq", [["jq", "-se", f"[({test}),({deploy.replace('.[1]', '.[3]')})]",
                            "criteria", "ctx", "tests", "obs"]], [0], lambda b: json.loads(b) == [True, True])
    command = ["agent-evidence", "--requirements", "criteria", "--context", "ctx",
               "--tests", "tests", "--observations", "obs"]
    measure("evidence", [command], [3],
            lambda b: (r := json.loads(b)["data"]["requirements"][0])["status"] == "unverified"
            and r["checks"][0]["status"] == "pass" and r["checks"][1]["reason"] == "digest mismatch")

    if baseline:
        criteria = json.loads(Path("criteria").read_text())
        criteria["requirements"][0]["checks"].append("ci")
        save("criteria", criteria)
        records = json.loads(Path("obs").read_text())
        records["observations"].extend(dict(check="ci", exit_code=0, revision=rev, run_id="demo",
            target="stage", at="2025-01-02T00:00:00Z", source=f"job-{i}") for i in range(511))
        save("obs", records)
        print("512 observations bytes", Path("obs").stat().st_size)
        compare("evidence-512", command, 3, lambda b: len(json.loads(b)["sources"]) == 514)


parser = argparse.ArgumentParser()
parser.add_argument("--baseline", type=Path, help="directory containing v0.1.0 executables")
baseline = parser.parse_args().baseline
if baseline:
    import tiktoken
    baseline = baseline.resolve()
    enc = tiktoken.get_encoding("o200k_base")
    print("o200k_base", tiktoken.__version__)
    for name in ("agent-context", "agent-test-results", "agent-evidence"):
        assert output(str(baseline / name), "--version") == f"{name} 0.1.0"
        print(output(name, "--version"))
    print("paired: case mode stdout stderr output_tokens total_tokens median_ms wins_of_63")
print(platform.system(), platform.release(), platform.machine(), platform.python_version(),
      output("git", "--version"), output("jq", "--version"), output("rustc", "-V"))
with tempfile.TemporaryDirectory() as work:
    os.chdir(work)
    bench()
