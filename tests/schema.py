"""Validate the real demo documents with jsonschema in CI."""
import json
import sys
from pathlib import Path

from jsonschema import Draft202012Validator, validate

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

criteria = json.loads(Path("criteria.json").read_text())
validator = Draft202012Validator(json.loads((root / "schemas/requirements.json").read_text()))
criterion = criteria["requirements"][0]
for check in ("ci", "merge", "artifact", "deployment", "http"):
    criterion["checks"] = [check]
    criterion["required_sources"] = {check: ["a", "b"]}
    validator.validate(criteria)
    criterion["checks"] = ["tests"]
    assert not validator.is_valid(criteria)
criterion["checks"] = ["tests", "ci"]
for invalid in (None, {}, {"tests": ["a"]}, {"other": ["a"]}, {"ci": []}, {"ci": ["a", "a"]},
                {"ci": ["bad id"]}, {"ci": [str(i) for i in range(513)]}):
    criterion["required_sources"] = invalid
    assert not validator.is_valid(criteria)
