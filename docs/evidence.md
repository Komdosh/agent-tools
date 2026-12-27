# Evaluate recorded evidence

Use this command to decide which requirements have supporting records and where to investigate a gap. It reads four local JSON files. It never contacts a forge, CI system or endpoint. Anyone able to fabricate the records can fabricate a pass. Collect records from trusted producers and protect the inputs, including the requirements and run manifest.

```sh
agent-evidence --requirements criteria.json --context context.json \
  --tests tests.json --observations checks.json
```

Save stdout from `agent-context` and `agent-test-results` directly as the middle two inputs. Passing inputs must have empty warnings. To prove a revision, context must identify a repository and provide the inspected path in its source record. The evaluator keeps this path out of its output. The [offline example](../examples/demo.sh) builds all four inputs and shows how a missing or rejected API check affects delivery.

## Specify a claim

Use one [requirements document](../schemas/requirements.json) per revision, run, task, target and artifact. Choose a unique run ID and set `since` to the earliest acceptable observation time. Use RFC 3339 with an offset for all timestamps.

```json
{
  "schema_version": 1,
  "revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "run_id": "trial-7", "task": "test", "target": "staging",
  "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "since": "2025-01-01T00:00:00Z",
  "endpoint": "/status", "field": "ready",
  "requirements": [
    {"id":"D1","text":"Deliver the build","checks":["tests","ci","merge","artifact","deployment"]},
    {"id":"D2","text":"Expose ready","checks":["http"]},
    {"id":"D3","text":"Upgrade old clients","checks":[],"not_applicable":"First release"}
  ]
}
```

All checks in a criterion are mandatory. Use distinct IDs and up to 128 criteria. A waiver requires a reason and an empty check list. Omit `endpoint` and `field` if no criterion needs HTTP. A separate document is needed to evaluate another endpoint or field. The revision is a full lowercase Git object ID. IDs use letters and digits from ASCII or `_.:-` and are at most 128 characters long.

### Require specific sources

Use the optional `required_sources` map when different jobs or probes supply the same check. For example, these criteria share a CI run.

```json
[
  {"id":"A","text":"Unit tests","checks":["ci"],"required_sources":{"ci":["unit"]}},
  {"id":"B","text":"Both suites","checks":["ci"],"required_sources":{"ci":["unit","integration"]}}
]
```

If only `unit` passes and `integration` is missing, A passes and B stays unverified. If `integration` fails, B fails. Each named source must supply a matching, passing observation for that check. Other sources cannot satisfy or fail the selected check. Full results reference only the selected observations for that check, including mismatches.

Each map key must appear in that criterion's `checks`. Use `ci`, `merge`, `artifact`, `deployment` or `http`. The `tests` check reads a separate test result. List 1 to 512 distinct source IDs per key. Omit the map when no sources are required.

## Supply observations

The [observations document](../schemas/observations.json) accepts up to 512 records. Each record identifies its source, check, run, revision, target and measurement time. Use a distinct source ID per check and measurement. An optional HTTP(S) URL stays in the input and can be found through the record index.

```json
{
  "schema_version": 1,
  "observations": [
    {
      "source":"probe-7", "check":"http", "run_id":"trial-7",
      "revision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "target":"staging", "at":"2025-01-02T03:04:05Z",
      "digest":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      "endpoint":"/status", "field":"ready", "status_code":200, "present":true
    }
  ]
}
```

With a matching context and this single observation, D2 passes. D1 still needs delivery evidence.

| Check | What must match or succeed |
| --- | --- |
| tests | The imported result must pass with at least one passing test, consistent totals, zero omitted failures, consecutively numbered report sources (starting at 1) with SHA-256 hashes and matched manifest provenance for the requested run, revision and task. |
| ci | The required CI job recorded `exit_code` equal to zero. |
| merge | The PR or MR state has `merged` equal to true. |
| artifact | The packaged `digest` matches the claim. |
| deployment | The observed `digest` matches and `healthy` is true. |
| http | The deployed `digest`, endpoint and field match. The probe observed a 2xx `status_code` and recorded `present` as true for the named top-level JSON field. This tests presence only. |

Use the same revision, run and target on every observation. Records outside that scope, before the cutoff or in the future cannot satisfy a check. A wrong digest, endpoint or field leaves a gap. For a missing field, supply the requested field name and `present: false`. Save raw responses separately. A URL or a verdict alone is insufficient.

## Interpret results

Read the overall exit code first. Invalid input or conflicting records (2) outrank a confirmed failure (1), which outranks incomplete evidence (3). Exit 0 means every criterion passed or has an explicit waiver. For checks without source selection, one matching pass suffices and matching outcomes must agree. Different sources may disagree only when every criterion using that check selects sources. Invalid observations, conflicting artifact mappings for one run and duplicate source/check pairs remain invalid across the whole document.

Inspect `data.requirements` in ID order for `pass`, `fail`, `unverified` or `not_applicable`. A missing or mismatched context revision prevents acceptance of active criteria. Each check lists its reason and zero-based references into the result's `sources`. For an observation, follow `index` into the input's `observations` array. Failed checks remain visible alongside gaps. Only use partial results from an invalid document for diagnosis.

The output includes requirement text, waiver reasons, IDs, revisions, digests and timestamps. Use public-safe labels and review those values before sharing. Keep input URLs and source files private if they contain sensitive data.
