#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git init -q --template= service
cd service
git -c user.name=Example -c user.email=demo@example.org commit -qm initial --allow-empty
rev=$(git rev-parse HEAD)
agent-context --path . >../context.json
cd ..
echo 'ready=true' >settings.txt
input=$(shasum -a 256 settings.txt | cut -d ' ' -f1)
cat >cases.json <<JSON
{"run_id":"demo","revision":"$rev","task":"test","cases":[["Shop","","ready"]]}
JSON
runner_exit=0
echo '<testsuite name="Shop" tests="1"><testcase name="ready"/></testsuite>' >report.xml || runner_exit=$?
printf '{"run_id":"demo","exit":%s,"expected_exit":0,"timeout":null}\n' "$runner_exit" >runner.json
hash=$(shasum -a 256 report.xml | cut -d ' ' -f1)
cat >run.json <<JSON
{"run_id":"demo","revision":"$rev","task":"test","inputs":[{"path":"settings.txt","sha256":"$input"}],
 "reports":[{"path":"report.xml","sha256":"$hash"}]}
JSON
agent-test-results --input report.xml --run-manifest run.json --expected-cases cases.json >tests.json
a=sha256:$(printf '%064d' 1)
b=sha256:$(printf '%064d' 2)
cat >criteria.json <<JSON
{"schema_version":1,"revision":"$rev","run_id":"demo","task":"test","target":"staging","digest":"$a",
 "since":"2026-01-01T00:00:00Z","endpoint":"/status","field":"ready","requirements":[
 {"id":"AC-1","text":"Delivery","checks":["tests","ci","merge","artifact","deployment"],"required_sources":{"ci":["sim-ci"]}},
 {"id":"AC-2","text":"API","checks":["http"]}]}
JSON
common="\"run_id\":\"demo\",\"revision\":\"$rev\",\"target\":\"staging\",\"at\":\"2026-01-02T00:00:00Z\""
scenario() {
	local extra='' code=0
	if [[ $# == 3 ]]; then
		extra=",{\"check\":\"http\",\"source\":\"sim-api\",$common,\"digest\":\"$2\",\"endpoint\":\"/status\",\"field\":\"ready\",\"status_code\":200,\"present\":$3}"
	fi
	cat >checks.json <<JSON
{"schema_version":1,"observations":[
 {"check":"ci","source":"sim-ci",$common,"exit_code":0},
 {"check":"merge","source":"sim-merge",$common,"merged":true},
 {"check":"artifact","source":"sim-build",$common,"digest":"$a"},
 {"check":"deployment","source":"sim-health",$common,"digest":"$a","healthy":true}
 $extra]}
JSON
	agent-evidence --requirements criteria.json --context context.json --tests tests.json --observations checks.json >result.json || code=$?
	cat result.json
	[[ $code == "$1" ]] || exit 1
	if [[ -n ${CHECK_SCHEMAS:-} ]]; then python3 "$CHECK_SCHEMAS" "$1"; fi
}
scenario 3
scenario 3 "$b" true
scenario 1 "$a" false
scenario 0 "$a" true

# Exercise the packaged workflow in this disposable checkout.
agent-doctor --task evidence --compact --strict >/dev/null
agent-pin tools >/dev/null
tools/agent-plan demo.plan add test "Run checks" "All checks pass" 1 >/dev/null
mkdir -p baseline candidate
echo "Example" >baseline/SKILL.md
cp baseline/SKILL.md candidate/
agent-skills status --active candidate --base baseline >/dev/null
cp report.xml run.json criteria.json checks.json cases.json settings.txt runner.json service/
cd service
echo "Example" >AGENTS.md
agent-workspace --brief >/dev/null
../tools/agent-lock --store ../locks --owner demo run test -- agent-check --require-runner --runner-result runner.json --expected-cases cases.json ../audit criteria.json checks.json run.json report.xml >/dev/null
for stage in context tests evidence; do
	[[ $(cat "../audit/$stage.exit") == 0 ]]
done
(cd .. && agent-check --verify audit --require-runner >/dev/null)
mkdir -m 700 ../session
agent-session ../session init >/dev/null
agent-session ../session add A Build "Package opens" 1 >/dev/null
agent-session ../session show >view.md
grep -q '0/1 verified' view.md
