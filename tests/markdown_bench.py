"""Measure full CLI latency with synthetic private sessions."""
import pathlib
import statistics
import subprocess
import sys
import tempfile
import time

session = pathlib.Path(sys.argv[1]).resolve()
for size in (1, 50, 250):
    with tempfile.TemporaryDirectory() as task:
        cmd = [session, task]
        subprocess.run(cmd + ["init"], check=True, capture_output=True)
        lines = "".join(f'add T{i:04} "Check release {i}" "All tests pass" 1\n'
                        for i in range(size))
        subprocess.run(cmd + ["batch"], input=lines.encode(), capture_output=True, check=True)
        samples = {"priority": [], "show": []}
        for i in range(23):
            priority = f"P{i % 2 + 2}"
            for args in (["priority", "T0000", priority], ["show"]):
                start = time.perf_counter_ns()
                result = subprocess.check_output(cmd + args)
                elapsed = (time.perf_counter_ns() - start) / 1e6
                assert f"0/{size} verified".encode() in result
                if args == ["show"]:
                    assert result.count(b"All tests pass") == size
                    assert f"| T0000 | {priority} |".encode() in result
                if i >= 2:
                    samples[args[0]].append(elapsed)
        for action, times in samples.items():
            print(size, action, round(statistics.median(times), 3), "ms")
