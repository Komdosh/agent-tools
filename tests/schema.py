"""Validate the real demo documents with jsonschema in CI."""
import json
import sys
from pathlib import Path

from jsonschema import validate

root = Path(__file__).resolve().parents[1]
for sample, schema in [
    ("context", "result-v1"), ("tests", "result-v1"), ("criteria", "requirements"),
    ("checks", "observations"), (root / "examples/invalid", "result-v1"), ("result", "result-v1"),
]:
    doc = json.loads(Path(f"{sample}.json").read_text())
    validate(doc, json.loads((root / "schemas" / f"{schema}.json").read_text()))

expected = {"3": "unverified", "1": "fail", "0": "pass"}[sys.argv[1]]
assert [(r["id"], r["status"]) for r in doc["data"]["requirements"]] == [
    ("AC-1", "pass"), ("AC-2", expected)
]
